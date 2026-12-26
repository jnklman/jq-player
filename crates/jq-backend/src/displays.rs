//! What the displays of effects show while something plays: the spectrum before and after an equalizer ([`Spectrum`]),
//! the levels at a compressor, limiter or gate with what it takes away ([`Dynamics`]), those at a Lo-Fi, the
//! sides that come out of a stereo ([`StereoField`]), how loud a delay or reverb is.
//!
//! The show thread only hands on which effects are looked at and the taps the engine gives for them
//! ([`jq_core::Runner::take_taps`]); all that has to be worked out is, on a thread of its own (`Displays`), which starts
//! with the first tap and sleeps while nothing is looked at. What it finds goes straight to the frontend
//! ([`DisplayFeed`]), past the show thread and apart from the state.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use jq_core::{EffectTap, MeterOf};
use jq_engine::{TapFrame, TapReader};
use jq_show::EffectType;

mod dynamics;
mod field;
mod spectrum;

pub use dynamics::{Dynamics, HISTORY, Moment};
pub use field::{StereoField, TRACE};
pub use spectrum::{Levels, POINTS, Spectrum, freq_of};

use dynamics::Follower;
use field::Scope;
use spectrum::Analyser;

/// Time between two looks while something is heard.
const INTERVAL: Duration = Duration::from_micros(33_333);
/// The same while all is silent: how late a sound shows at most.
const QUIET_INTERVAL: Duration = Duration::from_millis(100);
/// Without a frame for that long nothing plays any more (a device's callbacks can be this far apart).
const STALLED: Duration = Duration::from_millis(150);
/// A level display goes on that long after the last signal: its bars have fallen by then.
const FALLS: Duration = Duration::from_secs(4);
/// The bottom of all levels, in dB.
pub const SILENT_DB: f32 = -120.0;

/// What an effect that is looked at shows now.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectDisplay {
    /// [`MeterOf::CueEffect`] or [`MeterOf::BusEffect`].
    pub of: MeterOf,
    /// `None`: nothing is heard any more, and nothing else will come until something is.
    pub shown: Option<Shown>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Spectrum(Arc<Spectrum>),
    Dynamics(Arc<Dynamics>),
    Stereo(Arc<StereoField>),
    /// The loudest sample (1 = full scale) of each side since the last look, as it comes out of the effect.
    Level([f32; 2]),
}

/// Takes what the displays show, some 30 times a second as long as something is heard; called on the thread that works it
/// out. Of several for one effect the last one counts.
pub type DisplayFeed = Arc<dyn Fn(Vec<EffectDisplay>) + Send + Sync>;

/// `peak` (1 = full scale) in dB, not below [`SILENT_DB`].
fn level_db(peak: f32) -> f32 {
    if peak > 1e-6 { 20.0 * peak.log10() } else { SILENT_DB }
}

fn loudest(sides: [f32; 2], frame: [f32; 2]) -> [f32; 2] {
    [sides[0].max(frame[0].abs()), sides[1].max(frame[1].abs())]
}

enum Order {
    /// Only these are looked at.
    Watch(Vec<MeterOf>),
    Tap(EffectTap),
}

/// The show thread's end: nothing it does here ever waits.
pub(crate) struct Displays {
    feed: DisplayFeed,
    orders: Option<Sender<Order>>,
}

impl Displays {
    pub(crate) fn new(feed: DisplayFeed) -> Self {
        Self { feed, orders: None }
    }

    /// Only these effects are looked at; what is known of others is forgotten.
    pub(crate) fn watch(&mut self, of: Vec<MeterOf>) {
        // (Without a thread there is nothing to forget.)
        if let Some(orders) = &self.orders {
            let _ = orders.send(Order::Watch(of));
        }
    }

    pub(crate) fn tap(&mut self, tap: EffectTap) {
        let Err(mpsc::SendError(order)) = self.orders().send(Order::Tap(tap)) else { return };
        // The thread has died of a bug: another one.
        self.orders = None;
        let _ = self.orders().send(order);
    }

    fn orders(&mut self) -> &Sender<Order> {
        let feed = &self.feed;
        self.orders.get_or_insert_with(|| {
            let ((orders, taken), feed) = (mpsc::channel(), feed.clone());
            let thread = std::thread::Builder::new().name("jq-displays".into());
            // Without a thread there are no pictures, that is all.
            let _ = thread.spawn(move || run(&taken, &feed));
            orders
        })
    }
}

fn run(orders: &Receiver<Order>, feed: &DisplayFeed) {
    let mut desk = Desk::default();
    let mut last = Instant::now();
    loop {
        let order = match desk.interval() {
            None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(interval) => orders.recv_timeout(interval.saturating_sub(last.elapsed())),
        };
        match order {
            Ok(Order::Watch(of)) => desk.keep(&of),
            Ok(Order::Tap(tap)) => desk.take(tap),
            Err(RecvTimeoutError::Timeout) => {
                // (Longer only after a sleep, in which nothing was looked at.)
                let passed = last.elapsed().min(Duration::from_secs(1));
                last = Instant::now();
                let shown = desk.look(passed);
                if !shown.is_empty() {
                    feed(shown);
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// The effects looked at.
#[derive(Default)]
struct Desk {
    looks: Vec<Look>,
}

struct Look {
    of: MeterOf,
    kind: EffectType,
    /// `None` once the effect is no longer heard, while what was falls.
    reader: Option<TapReader>,
    /// How long nothing has come.
    waited: Duration,
    works: Works,
    /// What was told last was not the end.
    lively: bool,
}

enum Works {
    Spectrum(Box<Analyser>),
    Dynamics(Box<Follower>),
    Stereo(Box<Scope>),
    /// How long it has been silent.
    Level(Duration),
}

impl Works {
    fn new(kind: EffectType, rate: u32) -> Self {
        match kind {
            EffectType::Eq => Self::Spectrum(Box::new(Analyser::new(rate))),
            // (A Lo-Fi takes nothing away, but has a level on both sides as well.)
            EffectType::Compressor | EffectType::Gate | EffectType::Limiter | EffectType::Lofi => {
                Self::Dynamics(Box::new(Follower::new(rate)))
            }
            EffectType::Stereo => Self::Stereo(Box::new(Scope::new(rate))),
            EffectType::Delay | EffectType::Reverb => Self::Level(FALLS),
        }
    }
}

impl Desk {
    /// How long until the next look; `None`: there is nothing to look at.
    fn interval(&self) -> Option<Duration> {
        let lively = self.looks.iter().any(|look| look.lively);
        (!self.looks.is_empty()).then_some(if lively { INTERVAL } else { QUIET_INTERVAL })
    }

    fn keep(&mut self, of: &[MeterOf]) {
        self.looks.retain(|look| of.contains(&look.of));
    }

    /// Looks through `tap` from now on. What is shown of the effect goes on from where it is, unless the sample rate is
    /// another one.
    fn take(&mut self, EffectTap { of, kind, reader }: EffectTap) {
        let rate = reader.sample_rate();
        let at = self.looks.iter().position(|look| look.of == of);
        if let Some(at) = at
            && self.looks[at].kind == kind
            && self.looks[at].rate().is_none_or(|own| own == rate)
        {
            self.looks[at].reader = Some(reader);
            return;
        }
        let works = Works::new(kind, rate);
        let look =
            Look { of, kind, reader: Some(reader), waited: Duration::ZERO, works, lively: at.is_some() };
        match at {
            Some(at) => self.looks[at] = look,
            None => self.looks.push(look),
        }
    }

    /// What is to be shown after `passed`; only of those of which anything is heard, and once of one that has fallen
    /// silent.
    fn look(&mut self, passed: Duration) -> Vec<EffectDisplay> {
        let mut displays = Vec::new();
        for look in &mut self.looks {
            let shown = look.look(passed);
            if look.lively || shown.is_some() {
                look.lively = shown.is_some();
                displays.push(EffectDisplay { of: look.of.clone(), shown });
            }
        }
        self.looks.retain(|look| look.reader.is_some() || look.lively);
        displays
    }
}

impl Look {
    fn rate(&self) -> Option<u32> {
        match &self.works {
            Works::Spectrum(analyser) => Some(analyser.rate()),
            Works::Dynamics(follower) => Some(follower.rate()),
            Works::Stereo(scope) => Some(scope.rate()),
            Works::Level(_) => None,
        }
    }

    fn look(&mut self, passed: Duration) -> Option<Shown> {
        let (mut frames, mut out) = (0, [0.0; 2]);
        if let Some(reader) = &mut self.reader {
            let works = &mut self.works;
            reader.read(|part: &[TapFrame]| {
                frames += part.len();
                match works {
                    Works::Spectrum(analyser) => analyser.take(part),
                    Works::Dynamics(follower) => follower.take(part),
                    Works::Stereo(scope) => scope.take(part),
                    Works::Level(_) => out = part.iter().fold(out, |out, frame| loudest(out, frame.after)),
                }
            });
            if reader.is_closed() {
                self.reader = None;
            }
        }
        self.waited = if frames > 0 { Duration::ZERO } else { self.waited + passed };
        let stalled = self.waited >= STALLED || self.reader.is_none();
        match &mut self.works {
            Works::Spectrum(analyser) => analyser.look(passed, frames > 0, stalled).map(Shown::Spectrum),
            Works::Dynamics(follower) => {
                if frames == 0 && stalled {
                    follower.wait(passed);
                }
                follower.look().map(Shown::Dynamics)
            }
            Works::Stereo(scope) => {
                if frames == 0 && stalled {
                    scope.wait(passed);
                }
                scope.look(passed).map(Shown::Stereo)
            }
            Works::Level(silent) => {
                *silent = if out == [0.0; 2] { *silent + passed } else { Duration::ZERO };
                (*silent < FALLS).then_some(Shown::Level(out))
            }
        }
    }
}

#[cfg(test)]
mod tests;
