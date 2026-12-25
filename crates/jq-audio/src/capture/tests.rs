//! The supervision, with a source that only exists here, and what an engine hears of it.

use std::sync::MutexGuard;

use jq_engine::{AudioBuffer, EngineConfig, VoiceParams};

use super::*;

/// The world outside: what [`Fake`] finds.
#[derive(Default)]
struct World {
    /// Channels it opens with by default, and at most; `None` without the source.
    device: Option<(u16, u16)>,
    error: Option<fn() -> AudioError>,
    panics: bool,
    moved: bool,
    /// How often it was opened, and for how many channels last.
    opened: usize,
    asked: u16,
    /// Of the stream that runs.
    feed: Option<Feed>,
    channels: usize,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<World>>);

struct FakeStream(Fake);

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.0.world().feed = None;
    }
}

impl Fake {
    fn with(channels: u16, max: u16) -> Self {
        let fake = Self::default();
        fake.world().device = Some((channels, max));
        fake
    }

    fn world(&self) -> MutexGuard<'_, World> {
        lock(&self.0)
    }

    /// The stream delivers `packets` of `frames`, each sample the number of its channel in hundredths.
    fn deliver(&self, packets: usize, frames: usize) {
        let mut world = self.world();
        let channels = world.channels;
        let data: Vec<f32> = (0..frames * channels).map(|i| (i % channels + 1) as f32 / 100.0).collect();
        if let Some(feed) = &mut world.feed {
            (0..packets).for_each(|_| feed.push(&data, channels));
        }
    }

    fn fail(&self, code: u8) {
        if let Some(feed) = &self.world().feed {
            feed.pulse().pulse.failure.store(code, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl Source for Fake {
    type Stream = FakeStream;

    fn open(&mut self, channels: u16, wiring: &mut Wiring) -> Result<Opened<FakeStream>, AudioError> {
        let mut world = self.world();
        assert!(world.feed.is_none(), "opened twice");
        world.moved = false;
        assert!(!world.panics, "as cpal does");
        if let Some(error) = world.error {
            return Err(error());
        }
        let (default, max) = world.device.ok_or(AudioError::InputNotFound("Desk".into()))?;
        // One that is refused, as a size may be.
        drop(wiring.feed());
        let opened = default.max(channels.min(max));
        (world.feed, world.channels) = (Some(wiring.feed()), opened.into());
        (world.opened, world.asked) = (world.opened + 1, channels);
        let info = CaptureInfo { sample_rate: 48_000, channels: opened, ..CaptureInfo::default() };
        Ok(Opened { stream: FakeStream(self.clone()), info, max_channels: max })
    }

    fn moved(&mut self) -> bool {
        self.world().moved
    }
}

/// A worker whose time is made here.
pub(super) struct Bench<S: Source> {
    worker: Worker<S>,
    now: Instant,
}

impl Bench<Fake> {
    fn new(fake: Fake, routes: &[(RouteId, Channels)]) -> Self {
        Self::of(fake, routes)
    }

    fn fake(&self) -> &Fake {
        &self.worker.source
    }

    /// Three packets of 480 frames, which make it running.
    fn run(&mut self) {
        self.fake().deliver(3, 480);
        self.after(CHECK_INTERVAL);
    }
}

impl<S: Source> Bench<S> {
    pub(super) fn of(source: S, routes: &[(RouteId, Channels)]) -> Self {
        let worker = Worker::new(source, Arc::default(), routes.iter().copied().collect());
        let mut bench = Self { worker, now: Instant::now() };
        bench.after(Duration::ZERO);
        bench
    }

    /// Lets time pass, then has the worker look.
    pub(super) fn after(&mut self, time: Duration) {
        self.now += time;
        let started = Instant::now();
        self.worker.step(self.now);
        self.now += started.elapsed();
    }

    pub(super) fn state(&self) -> CaptureState {
        lock(&self.worker.shared.state).clone()
    }

    /// The routes that got readers, with the packet size these are made for.
    pub(super) fn readers(&self) -> Vec<(RouteId, usize)> {
        let readers = std::mem::take(&mut *lock(&self.worker.shared.readers));
        readers.into_iter().map(|(id, reader)| (id, reader.settings().packet)).collect()
    }
}

const MONO: Channels = Channels { left: 2, right: 2 };

#[test]
fn routes_get_their_readers_once_the_packets_are_known() {
    let mut bench = Bench::new(Fake::with(2, 2), &[(1, Channels::STEREO), (2, MONO)]);
    assert_eq!(bench.state().status, CaptureStatus::Opening);
    bench.fake().deliver(2, 480);
    bench.after(CHECK_INTERVAL);
    assert_eq!((bench.state().status, bench.readers()), (CaptureStatus::Opening, vec![]));
    bench.fake().deliver(1, 480);
    bench.after(CHECK_INTERVAL);
    let state = bench.state();
    assert_eq!(state.status, CaptureStatus::Running);
    assert_eq!(state.info.map(|i| (i.sample_rate, i.channels, i.packet)), Some((48_000, 2, 480)));
    assert_eq!(bench.readers(), [(1, 480), (2, 480)]);
    // One that is added later gets it at once, also the same one again.
    bench.worker.take(Request::Set(3, Channels::STEREO));
    bench.worker.take(Request::Set(1, Channels::STEREO));
    assert_eq!(bench.readers(), [(1, 480), (3, 480)]);
    // One that is removed does not leave a reader behind.
    bench.worker.take(Request::Set(4, Channels::STEREO));
    bench.worker.take(Request::Remove(4));
    assert_eq!(bench.readers(), []);
    // Larger packets need more in reserve: all get new ones.
    bench.fake().deliver(50, 960);
    bench.after(Duration::from_secs(1));
    assert_eq!(bench.readers(), [(1, 960), (2, 960), (3, 960)]);
    assert_eq!(bench.fake().world().opened, 1);
}

#[test]
fn a_source_that_is_not_there_is_looked_for_every_second() {
    let mut bench = Bench::new(Fake::default(), &[(1, Channels::STEREO)]);
    let missing = CaptureStatus::NotFound(Detail::AudioInputNotFound { name: "Desk".into() });
    assert_eq!(bench.state().status, missing);
    bench.fake().world().device = Some((2, 2));
    bench.after(RETRY_INTERVAL / 2);
    assert_eq!(bench.fake().world().opened, 0);
    bench.after(RETRY_INTERVAL);
    // It is not back before it delivers.
    assert_eq!(bench.state().status, missing);
    bench.run();
    assert_eq!((bench.state().status, bench.readers()), (CaptureStatus::Running, vec![(1, 480)]));
}

#[test]
fn a_lost_source_is_opened_again_with_new_readers() {
    let mut bench = Bench::new(Fake::with(2, 2), &[(1, Channels::STEREO)]);
    bench.run();
    bench.readers();
    bench.fake().fail(1);
    bench.after(CHECK_INTERVAL);
    let state = bench.state();
    assert_eq!((state.status, state.info), (CaptureStatus::Failed(Detail::AudioDeviceGone), None));
    assert!(bench.fake().world().feed.is_none(), "closed");
    bench.fake().world().error = Some(|| AudioError::InputDenied);
    bench.after(RETRY_INTERVAL);
    assert_eq!(bench.state().status, CaptureStatus::Failed(Detail::AudioInputDenied));
    bench.fake().world().error = None;
    bench.after(RETRY_INTERVAL);
    bench.run();
    assert_eq!((bench.state().status, bench.readers()), (CaptureStatus::Running, vec![(1, 480)]));
}

#[test]
fn a_source_that_stands_still_is_lost() {
    let mut bench = Bench::new(Fake::with(2, 2), &[]);
    bench.run();
    bench.after(Duration::from_millis(900));
    assert_eq!(bench.state().status, CaptureStatus::Running);
    bench.after(Duration::from_millis(900));
    assert_eq!(bench.state().status, CaptureStatus::Failed(Detail::AudioNoData));
}

#[test]
fn a_panic_of_the_host_does_not_end_the_supervision() {
    let fake = Fake::with(2, 2);
    fake.world().panics = true;
    let mut bench = Bench::new(fake, &[]);
    assert_eq!(bench.state().status, CaptureStatus::Failed(Detail::AudioStopped));
    bench.fake().world().panics = false;
    bench.after(RETRY_INTERVAL);
    bench.run();
    assert_eq!(bench.state().status, CaptureStatus::Running);
}

#[test]
fn a_new_default_and_an_output_that_needs_the_driver_cost_no_second() {
    let mut bench = Bench::new(Fake::with(2, 2), &[(1, Channels::STEREO)]);
    bench.run();
    bench.fake().world().moved = true;
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.fake().world().opened, 2);
    bench.run();
    bench.fake().fail(DEFAULT_CHANGED);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.fake().world().opened, 3);
    bench.run();
    bench.readers();
    bench.fake().fail(TAKEN_BACK);
    bench.after(CHECK_INTERVAL);
    assert!(bench.fake().world().feed.is_none(), "it leaves");
    assert_eq!(bench.state().status, CaptureStatus::Opening);
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.fake().world().opened, 4);
    bench.run();
    assert_eq!(bench.readers(), [(1, 480)]);
}

#[test]
fn a_channel_the_source_does_not_have_is_a_problem_of_its_route_only() {
    let mut bench =
        Bench::new(Fake::with(2, 2), &[(1, Channels::STEREO), (2, Channels { left: 2, right: 3 })]);
    bench.run();
    let state = bench.state();
    assert_eq!(state.status, CaptureStatus::Running);
    let problem = Detail::AudioInputChannel { channel: 3, channels: 2 };
    assert_eq!(state.problems, BTreeMap::from([(2, problem)]));
    assert_eq!(bench.readers().len(), 2);
    bench.worker.take(Request::Set(2, Channels::mono(0)));
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.state().problems[&2], Detail::AudioInputChannel { channel: 0, channels: 2 });
    bench.worker.take(Request::Remove(2));
    bench.after(CHECK_INTERVAL);
    assert!(bench.state().problems.is_empty());
    assert_eq!(bench.fake().world().opened, 1);
}

#[test]
fn a_source_with_more_channels_than_it_opened_with_is_opened_again_for_them() {
    let mut bench = Bench::new(Fake::with(2, 8), &[(1, Channels::STEREO)]);
    bench.run();
    bench.worker.take(Request::Set(2, Channels::mono(6)));
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.fake().world().opened, 2);
    assert_eq!(bench.fake().world().asked, 6);
    bench.run();
    assert!(bench.state().problems.is_empty());
    // Beyond all it has: once more, for those there are, and then no more.
    bench.worker.take(Request::Set(2, Channels::mono(12)));
    bench.after(CHECK_INTERVAL);
    bench.run();
    bench.after(CHECK_INTERVAL);
    assert_eq!(bench.fake().world().opened, 3);
    assert_eq!(bench.state().problems[&2], Detail::AudioInputChannel { channel: 12, channels: 8 });
}

#[test]
fn digital_silence_is_noticed() {
    let mut bench = Bench::new(Fake::with(2, 2), &[]);
    bench.run();
    let zeros = |bench: &mut Bench<Fake>, packets: usize| {
        for _ in 0..packets {
            if let Some(feed) = &mut bench.fake().world().feed {
                feed.push(&[0i16; 960], 2);
            }
            bench.after(Duration::from_millis(500));
        }
    };
    zeros(&mut bench, 4);
    assert!(!bench.state().silent);
    zeros(&mut bench, 4);
    assert!(bench.state().silent);
    assert_eq!(bench.state().status, CaptureStatus::Running);
    bench.fake().deliver(1, 480);
    bench.after(CHECK_INTERVAL);
    assert!(!bench.state().silent);
}

#[test]
fn an_engine_hears_the_routed_channels_also_after_a_loss() {
    let mut bench = Bench::new(Fake::with(4, 4), &[(0, Channels { left: 4, right: 2 })]);
    let (mut controller, mut mixer) = jq_engine::engine(EngineConfig::new(48_000, 2));
    let buffer = Arc::new(AudioBuffer::live(48_000, 0, AudioBuffer::ENDLESS));
    controller.play(VoiceParams::new(buffer)).unwrap();
    for _ in 0..2 {
        bench.run();
        for (route, reader) in std::mem::take(&mut *lock(&bench.worker.shared.readers)) {
            controller.connect_input(route as usize, reader).unwrap();
        }
        let mut out = [0.0; 960];
        for _ in 0..20 {
            bench.fake().deliver(1, 480);
            mixer.process(&mut out);
        }
        assert_eq!(out[958..], [0.04, 0.02]);
        bench.fake().fail(1);
        bench.after(CHECK_INTERVAL);
        for _ in 0..20 {
            mixer.process(&mut out);
        }
        assert_eq!(out, [0.0; 960]);
        bench.after(RETRY_INTERVAL);
    }
}

/// Waits for what a capture's own thread does.
fn until(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < Duration::from_secs(5), "never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn dropping_a_capture_closes_the_source() {
    let fake = Fake::with(2, 2);
    let source = fake.clone();
    let capture = Capture::start(move || source, BTreeMap::from([(1, Channels::STEREO)]));
    until(|| fake.world().feed.is_some());
    fake.deliver(3, 64);
    until(|| capture.state().status == CaptureStatus::Running);
    assert_eq!(capture.take_readers().len(), 1);
    capture.set_route(2, MONO);
    until(|| capture.take_readers().iter().any(|(id, _)| *id == 2));
    drop(capture);
    assert!(fake.world().feed.is_none());
}

#[test]
fn a_driver_that_hangs_holds_up_no_one() {
    let (free, hangs) = mpsc::channel::<()>();
    let start = Instant::now();
    let capture = Capture::start(
        move || {
            let _ = hangs.recv();
            Fake::default()
        },
        BTreeMap::new(),
    );
    capture.set_route(1, Channels::STEREO);
    assert_eq!(capture.state().status, CaptureStatus::Opening);
    drop(capture);
    assert!(start.elapsed() < Duration::from_secs(2));
    drop(free);
}
