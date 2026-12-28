//! The devices and programs behind the show's live inputs: opens what the runner's routes need ([`Runner::input_routes`]), hands in
//! the readers and tells how each input is doing.
//!
//! Inputs from the same source share one capture, with a route for each input and engine (a separate preview device's
//! engine runs at the main one's rate, so one capture serves both). What no route needs any more is closed after
//! [`GRACE`], so that an undo does not close and open a device; dropping [`Captures`] closes all at once. Closing waits
//! for the driver, so each capture is dropped on a thread of its own, and until then its source is not opened again.
//!
//! A program is taken over (`InputSource::Program::take_over`) as a whole or not at all: if one of its inputs says so,
//! the others play the same capture.
//!
//! A captured program that is also heard past its capture is told as [`DirectSound`]: twice if that is on the show's own
//! output. An output of ASIO cannot be told to be the same hardware as one of the system's, so there it is another one,
//! as is that of the preview, which the hall does not hear.
//!
//! The other computer's pilot tone comes in the same way: a route of its own beside the runner's, whose reader goes to an
//! [`Ear`], so an input can be a cue's and the tone's at once.
//!
//! Nothing here waits: opening, too, happens on the capture's own thread.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use jq_audio::{
    AudioError, Capture, CaptureInfo, CaptureSource, CaptureSpec, CaptureState, CaptureStatus, Channels, Ear,
    Heard, InputDevice, InputDeviceInfo, OutputInfo, OutputSpec, ProgramInfo, ProgramOutput, RouteId,
};
use jq_core::{InputEngine, InputPatches, InputSource, InputStatus, LocalSettings, Runner};
use jq_engine::InputReader;
use jq_i18n::Detail;
use jq_show::Show;

use jq_core::error::Error;

/// How long a capture stays open that no input needs.
const GRACE: Duration = Duration::from_secs(2);
/// How often the captures are asked how they are doing; readers are fetched with every tick.
const LOOK: Duration = Duration::from_millis(50);
/// Until a route gets another reader after the runner refused one.
const REFUSED: Duration = Duration::from_millis(100);
/// The route of the other computer's pilot tone; the runner's count up from 0.
const TONE: RouteId = RouteId::MAX;
/// After a dropout of the input so long it is not known whether a missing tone is due to that.
const UNSURE: Duration = Duration::from_secs(2);
/// So long after the last sound on any channel a device counts as alive: it is looked at that often, with room to spare.
const ALIVE: Duration = Duration::from_millis(400);
/// How long the output waits for inputs to leave its card. (It takes a few milliseconds.)
const LEAVING: Duration = Duration::from_millis(500);

/// The way to the system's audio inputs ([`SystemInputs`]); tests have another, so none of them opens a microphone.
pub trait InputOpener: Send + Sync {
    /// See [`Capture::open`]. Called on the show thread, so it must not wait.
    fn open(&self, spec: CaptureSpec, routes: Vec<(RouteId, Channels)>) -> Box<dyn OpenInput>;

    /// The input devices of a host (`None`: the system's default one). Slow.
    fn list(&self, host: Option<&str>) -> Result<InputDevices, Error>;

    /// The programs that can be captured (`None`: this system cannot do that). Slow.
    fn programs(&self) -> Result<Option<Vec<ProgramInfo>>, Error>;
}

/// A source being captured, see [`Capture`]. Dropping it closes the source and may wait for that.
pub trait OpenInput: Send {
    fn set_route(&self, id: RouteId, channels: Channels);
    fn remove_route(&self, id: RouteId);
    fn take_readers(&self) -> Vec<(RouteId, InputReader)>;
    fn state(&self) -> CaptureState;
}

impl OpenInput for Capture {
    fn set_route(&self, id: RouteId, channels: Channels) {
        self.set_route(id, channels);
    }

    fn remove_route(&self, id: RouteId) {
        self.remove_route(id);
    }

    fn take_readers(&self) -> Vec<(RouteId, InputReader)> {
        self.take_readers()
    }

    fn state(&self) -> CaptureState {
        self.state()
    }
}

/// The inputs of this computer.
pub struct SystemInputs;

impl InputOpener for SystemInputs {
    fn open(&self, spec: CaptureSpec, routes: Vec<(RouteId, Channels)>) -> Box<dyn OpenInput> {
        Box::new(Capture::open(spec, routes))
    }

    fn list(&self, host: Option<&str>) -> Result<InputDevices, Error> {
        let failed = |e: AudioError| Error::from(e.detail());
        let devices = jq_audio::list_input_devices(host).map_err(failed)?;
        let host = host.map_or_else(jq_audio::default_host_name, str::to_owned);
        Ok(InputDevices { hosts: jq_audio::host_names(), host, devices })
    }

    fn programs(&self) -> Result<Option<Vec<ProgramInfo>>, Error> {
        jq_audio::list_programs().map_err(|e| Error::from(e.detail()))
    }
}

/// The audio hosts, the one listed and its input devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputDevices {
    pub hosts: Vec<String>,
    pub host: String,
    pub devices: Vec<InputDeviceInfo>,
}

/// How an input is doing, for the settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputState {
    pub status: InputStatus,
    /// What it runs on, while it does.
    pub device: Option<CaptureInfo>,
    /// Dropouts since the device was opened, as far as the host tells.
    pub xruns: u32,
    /// Where a program is also heard at the moment, if it is.
    pub direct: Option<DirectSound>,
}

/// Where a captured program is heard past its capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectSound {
    /// On the show's output, so what cues play of it is heard twice. Maybe on others too.
    Doubled,
    /// On these outputs (their names).
    Elsewhere(Vec<String>),
}

/// Input id → its state, of the inputs in use and those tried.
pub type InputStates = BTreeMap<String, InputState>;

/// What of a source is captured. All inputs from one program get the same, however they spell it.
fn capture_of(source: &InputSource) -> (CaptureSource, Channels) {
    match source {
        InputSource::Device { host, device, channels } => {
            let channels = match channels[..] {
                [] => Channels::STEREO,
                [one] => Channels::mono(one),
                [left, right, ..] => Channels { left, right },
            };
            let device = InputDevice { host: host.clone(), device: device.clone() };
            (CaptureSource::Device(device), channels)
        }
        InputSource::Program { name, take_over } => {
            let name = name.trim().to_lowercase();
            (CaptureSource::Program { name, take_over: *take_over }, Channels::STEREO)
        }
    }
}

fn is_asio(source: &CaptureSource) -> bool {
    match source {
        CaptureSource::Device(device) => device.is_asio(),
        CaptureSource::Program { .. } => false,
    }
}

fn is_alsa(source: &CaptureSource) -> bool {
    match source {
        CaptureSource::Device(InputDevice { host: Some(host), .. }) => host == "ALSA",
        CaptureSource::Device(_) => jq_audio::default_host_name() == "ALSA",
        CaptureSource::Program { .. } => false,
    }
}

/// Whether the output has to be opened with its ASIO driver's inputs ([`OutputSpec::asio_inputs`]) for `sources`.
pub(super) fn needs_asio_inputs<'a>(
    output: &OutputSpec,
    sources: impl IntoIterator<Item = &'a InputSource>,
) -> bool {
    output.is_asio()
        && sources.into_iter().any(|source| match source {
            InputSource::Device { host, device, .. } => {
                InputDevice { host: host.clone(), device: device.clone() }.may_share_driver(output)
            }
            InputSource::Program { .. } => false,
        })
}

/// What the inputs of the show's cues come from, and those of `tried`, which take the place of the settings'.
pub(super) fn wanted_sources<'a>(
    show: &'a Show,
    settings: &'a LocalSettings,
    tried: Option<&'a InputPatches>,
) -> impl Iterator<Item = &'a InputSource> {
    let patches = tried.unwrap_or(&settings.input_routing);
    let used = show.used_inputs().into_iter().filter_map(|id| patches.get(id));
    used.chain(tried.into_iter().flat_map(|tried| tried.values())).map(|patch| &patch.source)
}

/// What a route is for.
enum For {
    /// An input of the show, in this engine.
    Input(String, InputEngine),
    Tone,
}

/// What comes in where the other computer's pilot tone is expected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToneIn {
    pub input: InputState,
    pub heard: Heard,
    /// The input itself is in question (no signal at all, dropouts), so that nothing is known of a tone that is missing.
    pub unsure: bool,
}

/// How the other computer's pilot tone is listened for.
struct Listening {
    source: InputSource,
    /// The tones listened for and noticed: the other computer's and this one's, in Hz.
    tones: (f64, f64),
    ear: Ear,
    now: ToneIn,
    xruns: u32,
    /// Until then a missing tone may be due to a dropout.
    unsure: Option<Instant>,
}

/// A route of the runner, or that of the pilot tone.
struct Line {
    of: For,
    /// As the runner has it.
    patched: InputSource,
    source: CaptureSource,
    channels: Channels,
    /// A capture has it.
    served: bool,
    /// When to ask for another reader, after one was refused.
    again: Option<Instant>,
}

impl Line {
    fn new(of: For, patched: InputSource) -> Self {
        let (source, channels) = capture_of(&patched);
        Self { of, patched, source, channels, served: false, again: None }
    }

    fn is_from(&self, source: &CaptureSource) -> bool {
        self.source == *source
    }
}

struct Open {
    source: CaptureSource,
    capture: Box<dyn OpenInput>,
    /// Since when no route needs it.
    unused: Option<Instant>,
}

/// What [`Captures::sync`] found.
#[derive(Default)]
pub(super) struct Synced {
    /// The problems of cues may be others now.
    pub problems: bool,
    /// There are new [`Captures::names`].
    pub names: bool,
}

/// See the module's documentation.
pub(super) struct Captures {
    opener: Arc<dyn InputOpener>,
    lines: BTreeMap<RouteId, Line>,
    open: Vec<Open>,
    /// Sources being closed; the other end goes once they are.
    closing: Vec<(CaptureSource, Receiver<()>)>,
    /// The engines' rate.
    rate: u32,
    /// When to look at the captures again.
    look: Option<Instant>,
    /// Whether this system can take programs over; Windows cannot, so that makes no other capture there.
    takes_over: bool,
    states: Arc<InputStates>,
    /// Names of devices and programs ([`InputSource::name_key`]), from when they were last open.
    names: BTreeMap<String, String>,
    /// Heard in place of the settings' ([`Runner::hear_inputs`]).
    pub tried: Option<InputPatches>,
    tone: Option<Listening>,
}

impl Listening {
    /// `sound`: when the device last had anything but digital silence, on any channel.
    fn note(&mut self, input: InputState, sound: Option<Instant>, now: Instant) {
        if input.xruns > self.xruns {
            self.unsure = Some(now + UNSURE);
        }
        self.xruns = input.xruns;
        let heard = self.ear.heard();
        // With digital silence on all channels it is the device that is muted. If the others sound it is well, and what is
        // missing is missing at the other end.
        let is_alive = sound.is_some_and(|at| now.saturating_duration_since(at) < ALIVE);
        let unsure = !matches!(input.status, InputStatus::Running | InputStatus::Silent)
            || (heard.blank && !is_alive)
            || self.unsure.is_some_and(|until| now < until);
        self.now = ToneIn { input, heard, unsure };
    }
}

impl Captures {
    pub fn new(opener: Arc<dyn InputOpener>, names: BTreeMap<String, String>) -> Self {
        Self {
            opener,
            lines: BTreeMap::new(),
            open: Vec::new(),
            closing: Vec::new(),
            rate: 0,
            look: None,
            takes_over: !cfg!(windows),
            states: Arc::default(),
            names,
            tried: None,
            tone: None,
        }
    }

    /// Listens for the pilot tone at `tones.0` Hz on `source`, noticing this computer's own at `tones.1`; `None`: no more.
    /// To be called again and again.
    pub fn listen(&mut self, source: Option<InputSource>, tones: (f64, f64)) {
        let is_same = |on: &Listening| Some(&on.source) == source.as_ref() && on.tones == tones;
        if self.tone.as_ref().map_or(source.is_none(), is_same) {
            return;
        }
        // (With another ear the input gets a new route as well.)
        self.drop_line(TONE);
        self.tone = source.map(|source| Listening {
            source,
            tones,
            ear: Ear::new(tones.0, tones.1),
            now: ToneIn::default(),
            xruns: 0,
            unsure: None,
        });
        if let Some(tone) = &self.tone {
            self.lines.insert(TONE, Line::new(For::Tone, tone.source.clone()));
        }
        self.look = None;
    }

    /// What comes in where the other computer's pilot tone is listened for, if it is.
    pub fn tone(&self) -> Option<&ToneIn> {
        self.tone.as_ref().map(|tone| &tone.now)
    }

    fn drop_line(&mut self, id: RouteId) {
        if let Some(line) = self.lines.remove(&id).filter(|line| line.served) {
            let open = self.open.iter().filter(|open| line.is_from(&open.source));
            open.for_each(|open| open.capture.remove_route(id));
        }
    }

    pub fn states(&self) -> &Arc<InputStates> {
        &self.states
    }

    pub fn names(&self) -> &BTreeMap<String, String> {
        &self.names
    }

    /// Whether an input is being opened, so that it is worth looking often.
    pub fn is_opening(&self) -> bool {
        self.states.values().any(|state| state.status == InputStatus::Opening)
    }

    /// What the runner's routes come from.
    pub fn sources(&self) -> impl Iterator<Item = &InputSource> {
        self.lines.values().map(|line| &line.patched)
    }

    /// Brings the devices in line with the routes of `runner`, whose engines run at the rate of `output`, where
    /// the show plays. For every tick: with nothing new it only compares the routes' ids and looks for readers.
    pub fn sync(&mut self, runner: &mut Runner, output: &OutputInfo, now: Instant) -> Synced {
        let rate = output.sample_rate;
        if self.rate != rate {
            // At another rate the devices are opened anew, as they run at the engine's if they can.
            self.close_where(|_| true);
            self.lines.retain(|&id, _| id == TONE);
            self.rate = rate;
        }
        let changed = self.follow(runner);
        let look = changed || self.look.is_none_or(|at| now >= at);
        if look {
            self.look = Some(now + LOOK);
            self.retire(now);
            self.serve();
        }
        self.hand_in(runner, now);
        if look { self.report(runner, output, now) } else { Synced::default() }
    }

    /// Takes the runner's routes over; whether there were changes.
    fn follow(&mut self, runner: &Runner) -> bool {
        let mut count = 0;
        let known = runner.input_routes().all(|route| {
            count += 1;
            self.lines.contains_key(&route.id)
        });
        if known && count == self.lines.keys().filter(|&&id| id != TONE).count() {
            return false;
        }
        let gone: Vec<RouteId> = (self.lines.keys().copied())
            .filter(|&id| id != TONE && !runner.input_routes().any(|route| route.id == id))
            .collect();
        gone.into_iter().for_each(|id| self.drop_line(id));
        for route in runner.input_routes() {
            self.lines.entry(route.id).or_insert_with(|| {
                Line::new(For::Input(route.input.clone(), route.engine), route.source.clone())
            });
        }
        self.agree();
        true
    }

    /// Has all routes from one program play the same capture, see the module's documentation.
    fn agree(&mut self) {
        let mut taken_over = BTreeSet::new();
        for line in self.lines.values() {
            if let InputSource::Program { name, take_over: true } = &line.patched {
                taken_over.insert(name.trim().to_lowercase());
            }
        }
        for (&id, line) in &mut self.lines {
            let CaptureSource::Program { name, take_over } = &line.source else { continue };
            let wanted = self.takes_over && taken_over.contains(name);
            if *take_over == wanted {
                continue;
            }
            if line.served {
                let open = self.open.iter().find(|open| line.is_from(&open.source));
                open.into_iter().for_each(|open| open.capture.remove_route(id));
            }
            line.source = CaptureSource::Program { name: name.clone(), take_over: wanted };
            (line.served, line.again) = (false, None);
        }
    }

    /// Closes the captures no route has needed for a while. An ASIO driver goes at once: only one can be loaded.
    fn retire(&mut self, now: Instant) {
        let lines = &self.lines;
        for open in &mut self.open {
            let used = lines.values().any(|line| line.is_from(&open.source));
            open.unused = if used { None } else { open.unused.or(Some(now)) };
        }
        self.close_where(|open| {
            open.unused
                .is_some_and(|since| is_asio(&open.source) || now.saturating_duration_since(since) >= GRACE)
        });
    }

    /// Gives the routes that have none a capture.
    fn serve(&mut self) {
        self.closing.retain(|(_, closed)| closed.try_recv() == Err(TryRecvError::Empty));
        let waiting: Vec<RouteId> = self.lines.iter().filter(|(_, l)| !l.served).map(|(&id, _)| id).collect();
        for id in waiting {
            let Some(line) = self.lines.get_mut(&id).filter(|line| !line.served) else { continue };
            let (source, channels) = (line.source.clone(), line.channels);
            if let Some(open) = self.open.iter().find(|open| open.source == source) {
                open.capture.set_route(id, channels);
                line.served = true;
                continue;
            }
            let in_the_way = |of: &CaptureSource| *of == source || (is_asio(of) && is_asio(&source));
            if self.closing.iter().any(|(of, _)| in_the_way(of)) {
                continue;
            }
            // With all its routes at once, so that it is opened with the channels they need.
            let mut routes = Vec::new();
            for (&id, line) in &mut self.lines {
                if line.is_from(&source) {
                    routes.push((id, line.channels));
                    line.served = true;
                }
            }
            let spec = CaptureSpec { source: source.clone(), sample_rate: self.rate };
            let capture = self.opener.open(spec, routes);
            self.open.push(Open { source, capture, unused: None });
        }
    }

    /// Hands the readers that have come up to the runner.
    fn hand_in(&mut self, runner: &mut Runner, now: Instant) {
        for open in &self.open {
            for (id, reader) in open.capture.take_readers() {
                // (One of a route that has just gone, or goes to another source by now, is dropped.)
                if !self.lines.get(&id).is_some_and(|line| line.is_from(&open.source)) {
                    continue;
                }
                if id == TONE {
                    if let Some(tone) = &self.tone {
                        tone.ear.connect(reader);
                    }
                } else if let Some(line) = self.lines.get_mut(&id) {
                    line.again = (!runner.connect_input(id, reader)).then(|| now + REFUSED);
                }
            }
        }
        for (&id, line) in &mut self.lines {
            if line.again.is_some_and(|at| now >= at)
                && let Some(open) = self.open.iter().find(|open| line.is_from(&open.source))
            {
                open.capture.set_route(id, line.channels);
                line.again = None;
            }
        }
    }

    /// Tells the runner how the inputs are doing; it knows itself what is news.
    fn report(&mut self, runner: &mut Runner, output: &OutputInfo, now: Instant) -> Synced {
        let mut synced = Synced::default();
        let captures: Vec<(&CaptureSource, CaptureState)> =
            self.open.iter().map(|open| (&open.source, open.capture.state())).collect();
        let mut states = InputStates::new();
        for (id, line) in &self.lines {
            let capture = captures.iter().find(|(of, _)| line.is_from(of)).map(|(_, state)| state);
            if let Some(info) = capture.and_then(|state| state.info.as_ref())
                && let Some(key) = line.patched.name_key()
                && self.names.get(&key) != Some(&info.device)
            {
                self.names.insert(key, info.device.clone());
                synced.names = true;
            }
            let state = capture
                .map(|state| state_of(*id, state, &line.patched, &self.names, output))
                .unwrap_or_default();
            match &line.of {
                For::Input(input, InputEngine::Main) => {
                    runner.set_input_doubled(input, state.direct == Some(DirectSound::Doubled));
                    synced.problems |= runner.set_input_status(input, state.status.clone());
                    states.insert(input.clone(), state);
                }
                For::Input(input, _) => {
                    states.entry(input.clone()).or_insert(state);
                }
                For::Tone => {
                    if let Some(tone) = &mut self.tone {
                        tone.note(state, capture.and_then(|state| state.sound), now);
                    }
                }
            }
        }
        if states != *self.states {
            self.states = Arc::new(states);
        }
        synced
    }

    /// Before the output is opened again: captures leave its ASIO driver or its card by ALSA, or it would find them in
    /// its way (some cards keep the rate and the buffer size of whatever runs on them). They are opened again with the
    /// next [`Captures::sync`].
    pub fn leave_devices(&mut self) {
        self.close_where(|open| is_asio(&open.source) || is_alsa(&open.source));
        // (For ASIO the output waits itself.)
        let until = Instant::now() + LEAVING;
        for (_, closed) in self.closing.iter().filter(|(source, _)| is_alsa(source)) {
            let _ = closed.recv_timeout(until.saturating_duration_since(Instant::now()));
        }
    }

    fn close_where(&mut self, which: impl Fn(&Open) -> bool) {
        for index in (0..self.open.len()).rev() {
            if which(&self.open[index]) {
                let open = self.open.swap_remove(index);
                self.lines
                    .values_mut()
                    .filter(|line| line.is_from(&open.source))
                    .for_each(|line| line.served = false);
                self.close(open);
            }
        }
    }

    fn close(&mut self, open: Open) {
        let Open { source, capture, .. } = open;
        let (done, closed) = mpsc::channel::<()>();
        // (Should there be no thread to be had, it is dropped here.)
        let _ = std::thread::Builder::new().name("jq-input-close".into()).spawn(move || {
            drop(capture);
            drop(done);
        });
        self.closing.push((source, closed));
    }
}

impl Drop for Captures {
    /// No microphone stays open after its show.
    fn drop(&mut self) {
        self.close_where(|_| true);
    }
}

/// The state of the input with the route `id`, patched to `source`. What is not there goes by its name if that is known.
fn state_of(
    id: RouteId,
    capture: &CaptureState,
    source: &InputSource,
    names: &BTreeMap<String, String>,
    output: &OutputInfo,
) -> InputState {
    let known = || source.name_key().and_then(|key| names.get(&key)).cloned();
    let status = match &capture.status {
        _ if capture.problems.contains_key(&id) => InputStatus::Failed(capture.problems[&id].clone()),
        CaptureStatus::Opening => InputStatus::Opening,
        // (Once it plays again it is not muted, whenever that is found out.)
        CaptureStatus::Running if capture.silent && capture.direct.muted => InputStatus::Muted,
        CaptureStatus::Running if capture.silent => InputStatus::Silent,
        CaptureStatus::Running => InputStatus::Running,
        CaptureStatus::NotFound(Detail::AudioInputNotFound { name }) => {
            let name = known().unwrap_or_else(|| name.clone());
            InputStatus::NotFound(Detail::AudioInputNotFound { name })
        }
        CaptureStatus::NotFound(Detail::AudioProgramNotRunning { name }) => {
            let as_patched = match source {
                InputSource::Program { name, .. } => name,
                InputSource::Device { .. } => name,
            };
            let name = known().unwrap_or_else(|| as_patched.clone());
            InputStatus::NotFound(Detail::AudioProgramNotRunning { name })
        }
        CaptureStatus::NotFound(why) => InputStatus::NotFound(why.clone()),
        CaptureStatus::Failed(why) => InputStatus::Failed(why.clone()),
    };
    let direct = direct_sound(&capture.direct.outputs, output);
    InputState { status, device: capture.info.clone(), xruns: capture.xruns, direct }
}

/// What it means that a captured program is heard on the outputs `heard_on` while the show plays on `output`.
fn direct_sound(heard_on: &[ProgramOutput], output: &OutputInfo) -> Option<DirectSound> {
    if heard_on.iter().any(|on| output.is_on(on)) {
        return Some(DirectSound::Doubled);
    }
    let names: Vec<String> = heard_on.iter().map(|on| on.name.clone()).collect();
    (!names.is_empty()).then_some(DirectSound::Elsewhere(names))
}

#[cfg(test)]
pub(crate) mod tests;
