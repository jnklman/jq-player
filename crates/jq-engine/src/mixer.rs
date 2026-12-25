use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jq_i18n::{Detail, RegionProblem};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::buffer::AudioBuffer;
use crate::bus::{BLOCK_FRAMES, Busses, Frame, Matrix, Sends, VoiceOut};
use crate::duck::{DuckSettings, Ducks, Link, MIN_DUCK_HOLD};
use crate::input::{InputReader, Inputs};
use crate::pool::StretchUnit;
use crate::ramp::{Curve, Ramp};
use crate::resample::kernel_table;
use crate::stream::{NO_POSITION, StreamData};
use crate::voice::{Context, LoopExit, LoopPass, LoopRegion, Out, Voice, VoiceId, VoiceParams};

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
pub(crate) const PAUSE_FADE: Duration = Duration::from_millis(10);

/// Blend of a hard stop (stop, STOP ALL, a fade of 0 s), against clicks.
const STOP_FADE: Duration = Duration::from_millis(10);

/// Blend at a voice's own end (end mark or end of file), against clicks
/// where the end lies in the middle of the audio. See
/// [`crate::VoiceParams::end_blend_frames`].
pub const END_BLEND: Duration = Duration::from_millis(10);

/// Blend from direct (or varispeed) playback over to the stretcher.
pub(crate) const SWITCH_FADE: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug)]
pub struct EngineConfig {
    pub sample_rate: u32,
    /// Channels per frame of the device stream.
    pub channels: usize,
    /// Upper bound of simultaneous voices; memory is reserved up front.
    pub max_voices: usize,
    /// How often positions and the peaks of busses are sent, per second.
    pub report_rate_hz: u32,
    /// Voices that can be stretched at once (pitch apart from the rate);
    /// made up front.
    pub stretchers: usize,
    /// Output frames of a stretcher's pre-roll per output frame of a
    /// callback.
    pub prime_ratio: u32,
}

impl EngineConfig {
    /// Few stretchers and a modest pre-roll; the app measures the machine
    /// and sets both (see [`EngineConfig::measured`]).
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        Self { sample_rate, channels, max_voices: 64, report_rate_hz: 30, stretchers: 4, prime_ratio: 8 }
    }

    /// With stretchers and pre-roll sized for this machine (takes a few
    /// milliseconds to measure).
    pub fn measured(sample_rate: u32, channels: usize) -> Self {
        let (stretchers, prime_ratio) = crate::pool::measure(sample_rate);
        Self { stretchers, prime_ratio, ..Self::new(sample_rate, channels) }
    }
}

/// Control thread → audio thread.
// Boxing what a voice starts with, or its sends, would free memory on the audio
// thread.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Command {
    Play {
        id: VoiceId,
        params: VoiceParams,
        /// Position slot claimed in a streamed buffer.
        slot: Option<usize>,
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
    /// Moves the gain of an input slot, which stays with it whatever is connected.
    SetInputGain {
        slot: usize,
        gain: f32,
        frames: u32,
    },
}

/// Which of a voice's moves [`Command::Hold`] holds and [`Command::Freeze`] ends.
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
    /// The buffer (and loops, marks) travel back so they are freed outside
    /// the audio thread.
    Finished {
        id: VoiceId,
        buffer: Arc<AudioBuffer>,
        loops: Arc<[LoopRegion]>,
        marks: Arc<[usize]>,
    },
    /// The voice limit was reached; the voice never played.
    Rejected {
        id: VoiceId,
        buffer: Arc<AudioBuffer>,
        loops: Arc<[LoopRegion]>,
        marks: Arc<[usize]>,
    },
    Position {
        id: VoiceId,
        frame: usize,
        gain: f32,
        looping: bool,
        /// The loop played through and the pass, inside one.
        pass: Option<LoopPass>,
        /// In the silence after a pass of a loop with a delay: file frames
        /// left until the next pass starts.
        gap: Option<usize>,
        /// Balance as it is now (−1 … +1), also while a pan move runs.
        pan: f32,
        /// Rate and pitch as they are now (1 = original).
        rate: f32,
        pitch: f32,
    },
    /// A move was ended where it was ([`Controller::freeze`]), with the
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
    /// A bus's fader was ended where it was ([`Controller::freeze_bus`]) and
    /// stands at `gain` (linear, without the mute) from then on. With the
    /// queue full it comes later; not at all if a new move came first.
    BusFrozen {
        slot: usize,
        gain: f32,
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
    /// A duck slot let go ([`Controller::release_duck_slot`]) is back at 0 dB and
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
    /// [`Controller::connect_input`] (live with the first frames, dry if none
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
    /// The voice left a loop released by [`Controller::exit_loop`]; `last`:
    /// no other released loop is still ahead.
    LoopExited {
        id: VoiceId,
        last: bool,
    },
}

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

/// Creates the two halves of the engine: the [`Controller`] stays on the
/// control thread, the [`Mixer`] moves into the audio callback.
///
/// Every bus begins with its fader at 0 dB and unmuted, the matrix empty: until
/// [`Controller::set_matrix`] says where the busses go, only voices straight to
/// the device ([`VoiceOut::Direct`]) are heard, and nothing comes out of a
/// channel it was not meant for. As long as no bus sounds, a matrix and a mute
/// take effect at once, so what is set up before the first voice holds from its
/// first sample.
pub fn engine(config: EngineConfig) -> (Controller, Mixer) {
    let queue = 1024.max(config.max_voices * 4);
    let (cmd_tx, cmd_rx) = RingBuffer::new(queue);
    // Beside the mixer's `reserve` (4 per voice and 16) it has room for many
    // reports of all voices and busses: with 64 of each 29, a second's worth.
    // So many of each channel beside them. (With every input in use as well 23.)
    let (evt_tx, evt_rx) = RingBuffer::new(queue * 4 + config.channels * 29);
    // One matrix is on its way at a time, so the one before always has room.
    let (old_tx, old_rx) = RingBuffer::new(1);
    let report_every = (config.sample_rate / config.report_rate_hz.max(1)).max(1) as usize;
    let controller = Controller {
        commands: cmd_tx,
        events: evt_rx,
        config,
        claims: Vec::new(),
        matrix: Matrix::default(),
        matrix_sent: false,
        old_matrices: old_rx,
        next_matrix: None,
    };
    let mixer = Mixer {
        voices: Vec::with_capacity(config.max_voices),
        commands: cmd_rx,
        events: evt_tx,
        // Every voice can start, finish, reach its end mark and leave a loop
        // in one callback, and a few more be rejected; reports (positions,
        // peaks, frozen values) never take that room.
        reserve: config.max_voices * 4 + 16,
        channels: config.channels,
        channel_peaks: vec![ChannelPeak::default(); config.channels].into(),
        report_every,
        since_report: 0,
        stop_frames: (STOP_FADE.as_secs_f64() * config.sample_rate as f64).round() as u32,
        switch_frames: (SWITCH_FADE.as_secs_f64() * config.sample_rate as f64).round() as u32,
        pool: (0..config.stretchers).map(|_| StretchUnit::new(config.sample_rate)).collect(),
        table: kernel_table(),
        prime_ratio: config.prime_ratio.max(1),
        busses: Busses::new(),
        old_matrices: old_tx,
        frames: vec![[0.0; 2]; BLOCK_FRAMES].into(),
        levels: vec![0.0; BLOCK_FRAMES].into(),
        ducks: Ducks::new(config.sample_rate),
        links: vec![Link::default(); BLOCK_FRAMES].into(),
        inputs: Inputs::new(config.sample_rate),
    };
    (controller, mixer)
}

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
    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn frames(&self, d: Duration) -> u32 {
        (d.as_secs_f64() * self.config.sample_rate as f64).round() as u32
    }

    pub fn play(&mut self, params: VoiceParams) -> Result<VoiceId, EngineError> {
        let params = params.plain_if_live();
        self.validate(&params)?;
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
        if let Err(e) = self.send(Command::Play { id, params, slot }) {
            if let Some(stream) = stream {
                stream.release_slot(id.0);
            }
            return Err(e);
        }
        if let (Some(stream), Some(_)) = (stream, slot) {
            self.claims.push((id, stream));
        }
        Ok(id)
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

    /// See [`Command::SetEnvelope`].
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

    /// Moves a voice's balance to `pan` over `d` (a pan cue).
    pub fn pan_to(&mut self, id: VoiceId, pan: f32, d: Duration, curve: Curve) -> Result<(), EngineError> {
        let frames = self.frames(d);
        self.send(Command::SetPan { id, pan, frames, curve })
    }

    /// Ends a voice after `STOP_FADE` (a paused one at once).
    pub fn stop(&mut self, id: VoiceId) -> Result<(), EngineError> {
        self.send(Command::Stop(id))
    }

    pub fn stop_all(&mut self) -> Result<(), EngineError> {
        self.send(Command::StopAll)
    }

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
    /// plays it ([`AudioBuffer::live`]), and voices on it go on through the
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

    /// See [`Command::SetSendRamp`].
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
        let (events, claims) = (&mut self.events, &mut self.claims);
        std::iter::from_fn(|| events.pop().ok()).inspect(|e| {
            // A voice that is gone no longer holds its stream's loops.
            if let Event::Finished { id, buffer, .. } | Event::Rejected { id, buffer, .. } = e
                && let Some(stream) = buffer.stream()
            {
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
        if !p.marks.is_sorted() {
            return Err(EngineError::InvalidRegion(RegionProblem::MarksUnsorted));
        }
        Ok(())
    }
}

/// The meter of a channel of the device.
#[derive(Clone, Copy, Default)]
struct ChannelPeak {
    /// The loudest since the last report.
    peak: f32,
    /// The last report was of a signal, so one of silence has to follow it.
    reported: bool,
}

impl ChannelPeak {
    fn take<'a>(&mut self, samples: impl Iterator<Item = &'a f32>) {
        // (A NaN is louder than nothing.)
        self.peak = samples.map(|s| s.abs()).fold(self.peak, |peak, s| if s > peak { s } else { peak });
    }

    /// What to report; `None` if it was silence and that is known already.
    fn report(&mut self) -> Option<f32> {
        let peak = std::mem::take(&mut self.peak);
        let due = peak > 0.0 || self.reported;
        self.reported = peak > 0.0;
        due.then_some(peak)
    }
}

/// Realtime half: sums the voices into the busses, and those (and the voices
/// that go past them) into the device buffer. Never allocates, locks or blocks.
pub struct Mixer {
    voices: Vec<Voice>,
    commands: Consumer<Command>,
    events: Producer<Event>,
    /// Event slots kept free for `Started`, `Finished`, `Rejected`, `NearEnd`
    /// and `LoopExited`: reports are only sent beyond them.
    reserve: usize,
    channels: usize,
    /// By channel of the device.
    channel_peaks: Box<[ChannelPeak]>,
    report_every: usize,
    since_report: usize,
    /// [`STOP_FADE`] in frames.
    stop_frames: u32,
    /// [`SWITCH_FADE`] in frames.
    switch_frames: u32,
    /// Stretchers not lent to a voice; never grows past its capacity.
    pool: Vec<StretchUnit>,
    /// Kernel of the varispeed interpolation.
    table: Arc<[f32]>,
    prime_ratio: u32,
    busses: Busses,
    /// Matrices no longer in use, back to the control thread.
    old_matrices: Producer<Box<Matrix>>,
    /// A voice's block and its level at each frame, before it is mixed.
    frames: Box<[Frame]>,
    levels: Box<[f32]>,
    ducks: Ducks,
    /// What passes between that voice and its duck slots.
    links: Box<[Link]>,
    inputs: Inputs,
}

impl Mixer {
    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn active_voices(&self) -> usize {
        self.voices.len()
    }

    /// Fills `out` (interleaved, `channels` per frame). All commands queued
    /// before this call take effect at the first frame, so voices started
    /// together run sample-synchronously.
    pub fn process(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        while let Some(cmd) = self.next_command() {
            self.apply(cmd);
        }

        let ctx = Context { table: &self.table, prime_ratio: self.prime_ratio };
        let channels = self.channels.max(1);
        let frames = out.len() / channels;
        for v in &mut self.voices {
            v.begin(frames, &ctx);
        }
        self.inputs.begin(frames);
        for block in out.chunks_mut(BLOCK_FRAMES * channels) {
            let length = block.len() / channels;
            self.inputs.read(length, &self.table);
            self.busses.begin_block();
            self.ducks.begin_block(length);
            for v in &mut self.voices {
                let links = &mut self.links[..length];
                let linked = v.links.begin_block();
                if linked {
                    self.ducks.read(v.links.obeys(), links);
                }
                let input = v.live.and_then(|slot| self.inputs.block(slot));
                let (frames, levels) = (&mut self.frames[..length], &mut self.levels[..length]);
                let played = v.render(frames, levels, links, input, &ctx);
                if linked {
                    self.ducks.feed(v.links.feeds(), &links[..played]);
                }
                let (frames, levels) = (&mut self.frames[..played], &self.levels[..played]);
                match &mut v.out {
                    Out::Busses(sends) => sends.add(&mut self.busses.strips, frames, levels),
                    Out::Direct(channel) => {
                        for (out, frame) in block.chunks_exact_mut(channels).zip(frames) {
                            if let Some([l, r]) = out.get_mut(*channel..*channel + 2) {
                                *l += frame[0];
                                *r += frame[1];
                            }
                        }
                    }
                }
            }
            self.ducks.finish_block(length);
            self.busses.finish_block(block, channels);
        }
        for v in &mut self.voices {
            v.end(frames, &ctx);
            if v.take_no_stretcher() {
                let _ = self.events.push(Event::NoStretcher(v.id));
            }
            if v.take_started() {
                let _ = self.events.push(Event::Started(v.id));
            }
            let (exits, last) = v.take_loop_exits();
            for i in 0..exits {
                let _ = self.events.push(Event::LoopExited { id: v.id, last: last && i + 1 == exits });
            }
            if v.take_near_end() {
                let _ = self.events.push(Event::NearEnd(v.id));
            }
        }
        for (channel, peak) in self.channel_peaks.iter_mut().enumerate() {
            peak.take(out.iter().skip(channel).step_by(channels));
        }
        // NaN (a bad float file) would pass the clamp: silence instead.
        for s in out.iter_mut() {
            *s = if s.is_nan() { 0.0 } else { s.clamp(-1.0, 1.0) };
        }

        let mut i = 0;
        while i < self.voices.len() {
            // With the event queue full (a control thread that has not polled
            // for very long), a finished voice waits silently for the next
            // callback, so its buffer is never freed here and its stream
            // slot comes back.
            if self.voices[i].is_finished() && self.events.slots() > 0 {
                let mut v = self.voices.swap_remove(i);
                if let Some(unit) = v.stretch.take() {
                    self.pool.push(unit);
                }
                if let Some(slot) = v.slot {
                    v.buffer.report_position(slot, NO_POSITION);
                }
                let _ = self.events.push(Event::Finished {
                    id: v.id,
                    buffer: v.buffer,
                    loops: v.loops,
                    marks: v.marks,
                });
            } else {
                i += 1;
            }
        }

        while self.events.slots() > self.reserve
            && let Some((slot, input)) = self.inputs.take_given_up()
        {
            let _ = self.events.push(Event::InputClosed { slot, input });
        }

        if self.old_matrices.slots() > 0
            && let Some(matrix) = self.busses.take_replaced()
        {
            let _ = self.old_matrices.push(matrix);
        }

        let room = self.events.slots().saturating_sub(self.reserve);
        for (slot, gain) in self.busses.take_frozen().take(room) {
            let _ = self.events.push(Event::BusFrozen { slot, gain });
        }

        let room = self.events.slots().saturating_sub(self.reserve);
        let used = self.ducks.used();
        for slot in self.ducks.take_free().take(room) {
            let _ = self.events.push(Event::DuckFree { slot });
        }
        if self.ducks.used() != used {
            self.voices.iter_mut().for_each(|v| v.links.keep(self.ducks.used()));
        }

        let room = self.events.slots().saturating_sub(self.reserve);
        for (slot, live) in self.inputs.take_news().take(room) {
            let _ = self.events.push(Event::InputLive { slot, live });
        }

        self.since_report += frames;
        // A control thread that has not polled for a while must not lose a
        // `Finished` (whose buffer would then be freed here) to reports.
        if self.since_report >= self.report_every && self.events.slots() > self.reserve + self.voices.len() {
            self.since_report = 0;
            for v in &self.voices {
                let _ = self.events.push(Event::Position {
                    id: v.id,
                    frame: v.position(),
                    gain: v.gain(&self.ducks),
                    looping: v.is_looping(),
                    pass: v.loop_pass(),
                    gap: v.loop_gap(),
                    pan: v.pan(),
                    rate: v.speed().0,
                    pitch: v.speed().1,
                });
            }
            let room = self.events.slots().saturating_sub(self.reserve);
            for (slot, [left, right]) in self.busses.take_peaks().take(room) {
                let _ = self.events.push(Event::BusPeak { slot, left, right });
            }
            let room = self.events.slots().saturating_sub(self.reserve);
            let due = self.channel_peaks.iter_mut().enumerate();
            let due = due.filter_map(|(channel, peak)| peak.report().map(|peak| (channel, peak)));
            for (channel, peak) in due.take(room) {
                let _ = self.events.push(Event::ChannelPeak { channel, peak });
            }
            let room = self.events.slots().saturating_sub(self.reserve);
            for (slot, level, down) in self.ducks.take_levels().take(room) {
                let _ = self.events.push(Event::DuckLevel { slot, level, down });
            }
            let room = self.events.slots().saturating_sub(self.reserve);
            for (slot, [left, right]) in self.inputs.take_peaks().take(room) {
                let _ = self.events.push(Event::InputPeak { slot, left, right });
            }
        }
    }

    /// The next command, if it can be carried out: a Play to be rejected waits
    /// for room in the event queue, like a finished voice, as its buffer
    /// would be freed here otherwise. So does another connection of an input
    /// while many given up could not be sent.
    fn next_command(&mut self) -> Option<Command> {
        if !self.inputs.can_connect() && matches!(self.commands.peek(), Ok(Command::ConnectInput { .. })) {
            return None;
        }
        if self.voices.len() == self.voices.capacity()
            && self.events.slots() == 0
            && matches!(self.commands.peek(), Ok(Command::Play { .. }))
        {
            return None;
        }
        self.commands.pop().ok()
    }

    fn apply(&mut self, cmd: Command) {
        match cmd {
            Command::Play { id, mut params, slot } => {
                if self.voices.len() == self.voices.capacity() {
                    let _ = self.events.push(Event::Rejected {
                        id,
                        buffer: params.buffer,
                        loops: params.loops,
                        marks: params.marks,
                    });
                } else {
                    params.feeds &= self.ducks.used();
                    params.obeys &= self.ducks.used();
                    let v =
                        Voice::new(id, params, slot, self.stop_frames, self.switch_frames, &mut self.pool);
                    self.voices.push(v);
                }
            }
            Command::Ramp { id, gain, frames, curve, stop } => {
                if let Some(v) = self.voice(id) {
                    v.ramp(gain, frames, curve, stop);
                }
            }
            Command::SetEnvelope { id, ramp, stop } => {
                if let Some(v) = self.voice(id) {
                    v.set_envelope(ramp, stop);
                }
            }
            Command::Stop(id) => {
                if let Some(v) = self.voice(id) {
                    v.stop();
                }
            }
            Command::StopAll => self.voices.iter_mut().for_each(Voice::stop),
            // Paused voices end at once (see `Voice::ramp`).
            Command::FadeAll { frames, curve } => {
                self.voices.iter_mut().for_each(|v| v.ramp(0.0, frames, curve, true));
            }
            Command::ExitLoop { id, exit, all, stop } => {
                if let Some(v) = self.voice(id) {
                    v.exit_loop(exit, all, stop);
                }
            }
            Command::Pause { id, frames } => {
                if let Some(v) = self.voice(id) {
                    v.pause(frames);
                }
            }
            Command::Resume { id, frames } => {
                if let Some(v) = self.voice(id) {
                    v.resume(frames);
                }
            }
            Command::Hold { id, ramp, held } => {
                if let Some(v) = self.voice(id) {
                    match ramp {
                        Held::Gain => v.hold_envelope(held),
                        Held::Pan => v.hold_pan(held),
                        Held::Speed => v.hold_speed(held),
                        Held::Send(slot) => v.hold_send(slot, held),
                    }
                }
            }
            Command::Freeze { id, ramp } => {
                // The answer leaves the events that must not be lost their room.
                let room = self.events.slots() > self.reserve;
                let Some(v) = self.voice(id) else { return };
                let frozen = match ramp {
                    Held::Gain => v.freeze_envelope(),
                    Held::Pan => v.freeze_pan(),
                    Held::Speed => v.freeze_speed(),
                    Held::Send(slot) => v.freeze_send(slot),
                };
                let send = if let Held::Send(slot) = ramp { v.send(slot) } else { 0.0 };
                let (envelope, pan, (rate, pitch)) = (v.envelope(), v.pan(), v.speed());
                if frozen && room {
                    let _ = self.events.push(Event::Frozen { id, ramp, envelope, pan, rate, pitch, send });
                }
            }
            Command::SetDuck { id, gain, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.set_duck(gain, frames, curve);
                }
            }
            Command::SetDuckLinks { id, feeds, obeys, frames } => {
                let used = self.ducks.used();
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
                    v.set_links(feeds & used, obeys & used, frames, &self.ducks);
                }
            }
            Command::SetDuckSlot { slot, settings, frames } => self.ducks.set(slot, settings, frames),
            Command::ReleaseDuckSlot { slot } => self.ducks.let_go(slot),
            Command::Seek { id, frame, crossfade_frames, rearm } => {
                if let Some(v) = self.voice(id) {
                    v.seek(frame, crossfade_frames, rearm);
                }
            }
            Command::SetTrim { id, gain, frames } => {
                if let Some(v) = self.voice(id) {
                    v.set_trim(gain, frames);
                }
            }
            Command::SetPan { id, pan, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.set_pan(pan, frames, curve);
                }
            }
            Command::SetSpeed { id, rate, pitch, frames, curve } => {
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
                    v.set_speed(rate, pitch, frames, curve, &mut self.pool);
                }
            }
            Command::SetSends { id, sends, frames } => {
                if let Some(v) = self.voice(id) {
                    v.set_sends(sends, frames);
                }
            }
            Command::MoveSend { id, slot, gain, frames, curve } => {
                if let Some(v) = self.voice(id) {
                    v.move_send(slot, gain, frames, curve);
                }
            }
            Command::SetSendRamp { id, slot, ramp } => {
                if let Some(v) = self.voice(id) {
                    v.set_send_ramp(slot, ramp);
                }
            }
            Command::SetBus { slot, gain, frames, curve } => self.busses.set_fader(slot, gain, frames, curve),
            Command::HoldBus { slot, held } => self.busses.hold_fader(slot, held),
            Command::FreezeBus { slot } => self.busses.freeze_fader(slot),
            Command::MuteBus { slot, muted, frames } => self.busses.mute(slot, muted, frames),
            Command::SetMatrix { matrix, frames } => self.busses.set_matrix(matrix, frames),
            Command::ConnectInput { slot, input } => self.inputs.connect(slot, input),
            Command::SetInputGain { slot, gain, frames } => self.inputs.set_gain(slot, gain, frames),
        }
    }

    fn voice(&mut self, id: VoiceId) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.id == id)
    }
}
