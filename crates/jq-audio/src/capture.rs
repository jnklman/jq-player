//! Captures: what comes in from a device or another program, for the engines' live inputs.
//!
//! A [`Capture`] is one source, open once, however many inputs use it: ASIO allows no more, and for the others it saves
//! streams. Its *routes* pick one or two of its channels, each for one input slot of one engine. A thread of its own (the
//! supervisor) opens the source, watches it, and opens it again each second while it is lost, so nothing here ever waits
//! for a driver.
//!
//! Each time a route gets a queue, the engine's end ([`InputReader`]) lies ready in [`Capture::take_readers`], for the
//! owner to connect it to its slot ([`jq_engine::Controller::connect_input`]): soon after the source is opened (also
//! again) or the route is added, and when the packet size turns out to be another. The voices on the slot go on.
//!
//! All kinds of sources share this: what is particular to one is a [`Source`], picked by [`CaptureSource`].

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jq_engine::{InputReader, InputSettings, input_queue};
use jq_i18n::Detail;

use crate::watch::{CHECK_INTERVAL, DEFAULT_CHANGED, RETRY_INTERVAL, TAKEN_BACK, Watch, failure_detail};
use crate::{AudioError, OutputSpec, asio, lock, realtime};

mod device;
mod feed;
mod program;
#[cfg(test)]
mod tests;

pub(crate) use device::held_input;
pub use device::{InputDeviceInfo, list_input_devices};
use feed::{Feed, Lines, Packets, feed};
pub(crate) use program::OWN_NODES;
#[cfg(target_os = "linux")]
pub(crate) use program::follow_graph;
pub use program::{
    DirectSound, ProgramInfo, ProgramOutput, is_same_program, list_programs, release_programs,
};

/// Longest that dropping a [`Capture`] waits for the source to close, so that it can be opened again right away.
const CLOSE_TIMEOUT: Duration = Duration::from_millis(300);
/// How long nothing but zeros comes in before a capture counts as silent. Every real converter has some noise.
const SILENCE: Duration = Duration::from_secs(3);

/// Names a route; the owner picks the numbers.
pub type RouteId = u64;

/// Which channels of a source a route takes, counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channels {
    pub left: u16,
    pub right: u16,
}

impl Channels {
    pub const STEREO: Self = Self { left: 1, right: 2 };

    /// One channel on both sides.
    pub fn mono(channel: u16) -> Self {
        Self { left: channel, right: channel }
    }

    fn highest(self) -> u16 {
        self.left.max(self.right)
    }

    /// The first of them that a source with `channels` does not have.
    fn missing_of(self, channels: u16) -> Option<u16> {
        [self.left, self.right].into_iter().find(|c| !(1..=channels).contains(c))
    }
}

/// What is captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureSource {
    Device(InputDevice),
    /// What another program plays, on whatever output: always stereo, at the engine's rate.
    Program {
        /// Its executable's name, e.g. "player.exe", in any case. Give all inputs from one program the same spelling, as
        /// they share a capture if they are equal.
        name: String,
        /// It is to be heard only here: for as long as the capture is open its streams are moved to it. Without effect on
        /// Windows, which cannot do that.
        take_over: bool,
    },
}

/// An audio input; every field falls back to the system default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputDevice {
    /// Host name, e.g. "WASAPI".
    pub host: Option<String>,
    /// Part of the device's description, or its exact id.
    pub device: Option<String>,
}

impl InputDevice {
    /// Whether it is meant to be captured through ASIO.
    pub fn is_asio(&self) -> bool {
        asio::is_meant(self.host.as_deref(), self.device.as_deref())
    }

    /// Whether it is on the ASIO driver of `output`, as far as the settings tell: then that has to be opened with
    /// [`OutputSpec::asio_inputs`]. Only two ids can tell that it is not.
    pub fn may_share_driver(&self, output: &OutputSpec) -> bool {
        let other = |a: &str, b: &str| a.starts_with("asio:") && b.starts_with("asio:") && a != b;
        let differ = self.device.as_deref().zip(output.device.as_deref()).is_some_and(|(a, b)| other(a, b));
        self.is_asio() && output.is_asio() && !differ
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSpec {
    pub source: CaptureSource,
    /// The engine's rate, which the source runs at if it offers it.
    pub sample_rate: u32,
}

/// How a capture is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum CaptureStatus {
    /// Not running yet, and nothing has failed so far.
    #[default]
    Opening,
    Running,
    /// The source is not there. It is looked for every second.
    NotFound(Detail),
    /// The source was lost or cannot be opened. It is tried again every second.
    Failed(Detail),
}

/// What a capture runs on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureInfo {
    pub host: String,
    /// Short name for display.
    pub device: String,
    /// Full description (manufacturer, type, connection) for tooltips.
    pub device_detail: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// Frames that come at once, as measured.
    pub packet: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CaptureState {
    pub status: CaptureStatus,
    /// While it is running.
    pub info: Option<CaptureInfo>,
    /// Routes with a channel that the source does not have; it is silent.
    pub problems: BTreeMap<RouteId, Detail>,
    /// It is running, but for a while nothing but digital silence has come in: muted, not plugged in, or the system
    /// keeps the signal back.
    pub silent: bool,
    /// When anything but digital silence last came in, on whatever channel; as it was opened if none has.
    pub sound: Option<Instant>,
    /// Gaps in what came in since it was opened, as far as the host tells (xruns).
    pub xruns: u32,
    /// Of a program: where else it is heard.
    pub direct: DirectSound,
}

/// What the supervisor shares with the [`Capture`].
#[derive(Default)]
struct Shared {
    state: Mutex<CaptureState>,
    readers: Mutex<BTreeMap<RouteId, InputReader>>,
}

enum Request {
    Set(RouteId, Channels),
    Remove(RouteId),
}

/// A source that is captured for as long as this lives. No method waits for the source; dropping it closes the source.
pub struct Capture {
    requests: Option<Sender<Request>>,
    closed: Receiver<()>,
    shared: Arc<Shared>,
}

impl Capture {
    /// Begins to open the source, with `routes` to begin with.
    pub fn open(spec: CaptureSpec, routes: impl IntoIterator<Item = (RouteId, Channels)>) -> Self {
        let sample_rate = spec.sample_rate;
        let routes = routes.into_iter().collect();
        match spec.source {
            CaptureSource::Device(device) => {
                Self::start(move || device::DeviceSource::new(device, sample_rate), routes)
            }
            CaptureSource::Program { name, take_over } => {
                Self::start(move || program::source(name, take_over, sample_rate), routes)
            }
        }
    }

    /// Runs the supervisor. The source is made on its thread, where it stays.
    fn start<S: Source>(
        source: impl FnOnce() -> S + Send + 'static,
        routes: BTreeMap<RouteId, Channels>,
    ) -> Self {
        realtime::keep_full_speed();
        let shared = Arc::new(Shared::default());
        let (requests, received) = mpsc::channel();
        let (closing, closed) = mpsc::channel();
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new().name("jq-audio-input".into()).spawn(move || {
            Worker::new(source(), thread_shared, routes).run(&received);
            drop(closing);
        });
        if spawned.is_err() {
            lock(&shared.state).status = CaptureStatus::Failed(Detail::AudioStopped);
        }
        Self { requests: Some(requests), closed, shared }
    }

    /// Adds a route, or changes the one with this id. Either way a new reader for it comes up, also if the channels are
    /// the same: say, for an engine that was made anew.
    pub fn set_route(&self, id: RouteId, channels: Channels) {
        self.request(Request::Set(id, channels));
    }

    pub fn remove_route(&self, id: RouteId) {
        self.request(Request::Remove(id));
    }

    fn request(&self, request: Request) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
    }

    /// Readers made since the last call, for the slots of their routes; of each route only the newest. One may still
    /// come up for a route removed a moment ago.
    pub fn take_readers(&self) -> Vec<(RouteId, InputReader)> {
        std::mem::take(&mut *lock(&self.shared.readers)).into_iter().collect()
    }

    pub fn state(&self) -> CaptureState {
        lock(&self.shared.state).clone()
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.requests.take();
        // A driver that hangs is left to the thread.
        let _ = self.closed.recv_timeout(CLOSE_TIMEOUT);
    }
}

/// A kind of source. It lives on the supervisor's thread, which may wait for it.
trait Source: 'static {
    /// The running source; dropping it closes it.
    type Stream;

    /// Finds and opens it, with at least `channels` channels if it has them. The running stream calls [`Feed::push`]
    /// with all it gets, and reports what ends it to the feed's pulse.
    fn open(&mut self, channels: u16, wiring: &mut Wiring) -> Result<Opened<Self::Stream>, AudioError>;

    /// Whether another source is meant by now than the one that is open.
    fn moved(&mut self) -> bool {
        false
    }

    /// What was last found out about where else the source is heard. This only reads it.
    fn direct_sound(&self) -> DirectSound {
        DirectSound::default()
    }
}

struct Opened<T> {
    stream: T,
    /// (Without the packet size.)
    info: CaptureInfo,
    /// Most channels it can be opened with.
    max_channels: u16,
}

/// Makes feeds for a source that is being opened. The last one is the one that counts, so a source may try several
/// ways.
#[derive(Default)]
struct Wiring {
    lines: Option<Lines>,
}

impl Wiring {
    fn feed(&mut self) -> Feed {
        let (feed, lines) = feed();
        self.lines = Some(lines);
        feed
    }
}

struct Up<T> {
    /// Held only to keep it running.
    _stream: T,
    lines: Lines,
    info: CaptureInfo,
    max_channels: u16,
    /// The channels it was opened for.
    needed: u16,
    watch: Watch,
    packets: Packets,
    /// When the last sound came in.
    sound: Instant,
}

enum Link<T> {
    Up(Box<Up<T>>),
    Down { retry: Instant },
}

struct Worker<S: Source> {
    source: S,
    shared: Arc<Shared>,
    routes: BTreeMap<RouteId, Channels>,
    link: Link<S::Stream>,
}

impl<S: Source> Worker<S> {
    fn new(source: S, shared: Arc<Shared>, routes: BTreeMap<RouteId, Channels>) -> Self {
        Self { source, shared, routes, link: Link::Down { retry: Instant::now() } }
    }

    fn run(mut self, requests: &Receiver<Request>) {
        self.step(Instant::now());
        loop {
            match requests.recv_timeout(CHECK_INTERVAL) {
                Ok(request) => {
                    self.take(request);
                    requests.try_iter().for_each(|request| self.take(request));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.step(Instant::now());
        }
    }

    fn take(&mut self, request: Request) {
        match request {
            Request::Set(id, channels) => {
                self.routes.insert(id, channels);
                // (Before the packet size is known, all routes wait for it.)
                if let Link::Up(up) = &mut self.link
                    && up.info.packet > 0
                {
                    connect(&self.shared, up, id, channels);
                }
            }
            Request::Remove(id) => {
                self.routes.remove(&id);
                lock(&self.shared.readers).remove(&id);
                if let Link::Up(up) = &mut self.link {
                    up.lines.remove(id);
                }
            }
        }
    }

    /// The channels that the routes need.
    fn needed(&self) -> u16 {
        self.routes.values().map(|c| c.highest()).max().unwrap_or(1)
    }

    /// Looks after the source; every [`CHECK_INTERVAL`] and after requests.
    fn step(&mut self, now: Instant) {
        let needed = self.needed();
        match &mut self.link {
            Link::Down { retry } if now >= *retry => self.open(now),
            Link::Down { .. } => {}
            Link::Up(up) => {
                if let Some(code) = up.watch.failure(now) {
                    // (Closes it.)
                    self.link = Link::Down { retry: now + RETRY_INTERVAL };
                    match code {
                        // Nothing is wrong with the source.
                        TAKEN_BACK => {
                            self.set_status(CaptureStatus::Opening);
                            self.link = Link::Down { retry: now + CHECK_INTERVAL };
                        }
                        DEFAULT_CHANGED => self.open(now),
                        _ => self.set_status(CaptureStatus::Failed(failure_detail(code))),
                    }
                    return;
                }
                let grows = needed > up.info.channels.max(up.needed) && up.max_channels > up.info.channels;
                if grows || self.source.moved() {
                    self.link = Link::Down { retry: now };
                    return self.open(now);
                }
                up.lines.flush();
                if let Some(packet) = up.packets.news(&up.lines.pulse, now) {
                    up.info.packet = u32::try_from(packet).unwrap_or(u32::MAX);
                    for (&id, &channels) in &self.routes {
                        connect(&self.shared, up, id, channels);
                    }
                }
                if up.lines.pulse.take_sound() {
                    up.sound = now;
                }
                if up.info.packet > 0 {
                    let state = CaptureState {
                        status: CaptureStatus::Running,
                        info: Some(up.info.clone()),
                        problems: problems(&self.routes, up.info.channels),
                        silent: now.duration_since(up.sound) >= SILENCE,
                        sound: Some(up.sound),
                        xruns: up.lines.pulse.xruns.load(Ordering::Relaxed),
                        direct: self.source.direct_sound(),
                    };
                    *lock(&self.shared.state) = state;
                }
            }
        }
    }

    fn open(&mut self, now: Instant) {
        let started = Instant::now();
        let needed = self.needed();
        let mut wiring = Wiring::default();
        // cpal panics where a device goes away while it is looked at.
        let opened = catch_unwind(AssertUnwindSafe(|| self.source.open(needed, &mut wiring)))
            .unwrap_or(Err(AudioError::Stopped));
        let opened = opened.and_then(|o| Ok((o, wiring.lines.take().ok_or(AudioError::Stopped)?)));
        // (It may have taken a while.)
        let now = now + started.elapsed();
        match opened {
            Ok((Opened { stream, info, max_channels }, lines)) => {
                let watch = Watch::new(lines.pulse.pulse.clone(), now);
                let packets = Packets::default();
                let up =
                    Up { _stream: stream, lines, info, max_channels, needed, watch, packets, sound: now };
                self.link = Link::Up(Box::new(up));
            }
            Err(e) => {
                self.link = Link::Down { retry: now + RETRY_INTERVAL };
                let absent = matches!(
                    e,
                    AudioError::NoDefaultInput
                        | AudioError::InputNotFound(_)
                        | AudioError::HostUnavailable { .. }
                        | AudioError::ProgramNotRunning(_)
                );
                let detail = e.detail();
                self.set_status(if absent {
                    CaptureStatus::NotFound(detail)
                } else {
                    CaptureStatus::Failed(detail)
                });
            }
        }
    }

    /// Not running, and why.
    fn set_status(&self, status: CaptureStatus) {
        *lock(&self.shared.state) = CaptureState { status, ..CaptureState::default() };
    }
}

/// Gives a route a new queue.
fn connect<T>(shared: &Shared, up: &mut Up<T>, id: RouteId, channels: Channels) {
    let (writer, reader) = input_queue(InputSettings::new(up.info.sample_rate, up.info.packet as usize));
    up.lines.set(id, channels, writer);
    lock(&shared.readers).insert(id, reader);
}

fn problems(routes: &BTreeMap<RouteId, Channels>, channels: u16) -> BTreeMap<RouteId, Detail> {
    let missing = |c: &Channels| c.missing_of(channels);
    routes
        .iter()
        .filter_map(|(&id, c)| Some((id, Detail::AudioInputChannel { channel: missing(c)?, channels })))
        .collect()
}
