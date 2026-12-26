//! What the meters of the busses and of the device's channels show ([`LevelMeters`]): one for the program, whatever
//! windows they are drawn in. It is fed past the store (`bridge.rs`), so only the meters ([`MeterView`]) are told of
//! it.
//!
//! A bar jumps up to a peak, stands for a moment ([`STAND`], longer than the pause between two reports) and falls
//! steadily ([`FALL`]) until a louder one comes. The window moves it by itself while it falls ([`FillMotion`]), so
//! nothing is drawn again for it: a report that a falling bar is still above changes nothing. The loudest of the last
//! second stays as a line; what reached full scale is marked until the operator takes the mark off.
//!
//! The only clock is a timer for the next moment at which something ends (a line goes, a bar has fallen to the bottom).
//! With nothing to end there is none: at rest nothing runs. With reduced motion a bar stands where the last report put
//! it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, FillMotion, Global, Task};
use jq_core::{LevelMeter, MeterOf};

mod displays;
mod key;
mod reduction;
mod view;

pub use displays::{EffectDisplays, EffectReading, shared_displays, watch_displays};
pub use key::KeyMeter;
pub use reduction::{ReductionMeter, share_of as taken_share};
pub use view::{MeterView, WIDTH as METER_WIDTH, paint_pair};

/// The bottom and the top of a meter (dBFS): 0 dB with an over range above it.
pub const FLOOR_DB: f32 = -60.0;
pub const TOP_DB: f32 = 6.0;
/// How long a bar stands at a peak before it falls.
const STAND: Duration = Duration::from_millis(100);
/// How fast a bar falls, in dB per second.
const FALL_DB: f32 = 24.0;
/// The same as a share of the meter per second.
const FALL: f32 = FALL_DB / (TOP_DB - FLOOR_DB);
/// How long the line of the loudest stays.
const HOLD: Duration = Duration::from_secs(1);

/// The share of a meter that `db` (dBFS) fills.
pub fn share_of(db: f32) -> f32 {
    ((db - FLOOR_DB) / (TOP_DB - FLOOR_DB)).clamp(0.0, 1.0)
}

/// The share of a meter that a sample of `peak` (1 = full scale) fills.
fn share(peak: f32) -> f32 {
    if peak > 0.0 { share_of(20.0 * peak.log10()) } else { 0.0 }
}

/// One side of a meter.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Side {
    /// The bar's share at a moment from which on it falls; `None`: it stands at 0 (or, with reduced motion, at `still`).
    fall: Option<(f32, Instant)>,
    still: f32,
    /// The line of the loudest: its share and until when it stays.
    line: Option<(f32, Instant)>,
}

impl Side {
    /// The bar at `now`, as a share of the meter.
    pub fn at(&self, now: Instant) -> f32 {
        match self.fall {
            Some(_) => self.motion(now).at(now),
            None => self.still,
        }
    }

    /// The bar as the window moves it.
    pub fn motion(&self, now: Instant) -> FillMotion {
        match self.fall {
            Some((fraction, since)) => FillMotion { fraction, per_second: -FALL, since, upward: true },
            None => FillMotion { fraction: self.still, per_second: 0.0, since: now, upward: true },
        }
    }

    /// The share of the line of the loudest, if there is one.
    pub fn line(&self) -> Option<f32> {
        self.line.map(|(share, _)| share)
    }

    /// Takes the share of a peak; whether anything looks different for it.
    fn take(&mut self, share: f32, still: bool, now: Instant) -> bool {
        let before = *self;
        if still {
            (self.fall, self.still) = (None, share);
        } else if share > 0.0 && share >= self.at(now) {
            (self.fall, self.still) = (Some((share, now + STAND)), 0.0);
        }
        if share > 0.0 && self.line.is_none_or(|(line, _)| share >= line) {
            self.line = Some((share, now + HOLD));
        }
        *self != before
    }

    /// When the bar has fallen to the bottom.
    fn falls_until(&self) -> Option<Instant> {
        self.fall.map(|(share, since)| since + Duration::from_secs_f32(share / FALL))
    }

    /// The next moment something of it ends.
    fn ends(&self) -> Option<Instant> {
        let line = self.line.map(|(_, until)| until);
        self.falls_until().into_iter().chain(line).min()
    }

    /// Ends what is over at `now`; whether anything was.
    fn end(&mut self, now: Instant) -> bool {
        let before = *self;
        if self.falls_until().is_some_and(|until| until <= now) {
            self.fall = None;
        }
        self.line = self.line.filter(|(_, until)| *until > now);
        *self != before
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// What a meter shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    /// Left and right; of a channel both are the same.
    pub sides: [Side; 2],
    /// It reached full scale since the mark was last taken off. (Not marked on a key, which nobody hears.)
    pub clipped: bool,
    /// Of a key: the cue lowers the others now.
    pub down: bool,
    /// Of a reduction ([`MeterOf::is_reduction`]): what is taken away, in dB, also where that is more than the meter
    /// shows.
    pub taken_db: f32,
}

/// All meters; one at rest without a clip mark is not in it.
#[derive(Default)]
pub struct LevelMeters {
    readings: HashMap<MeterOf, Reading>,
    /// Waits for the next moment something ends.
    timer: Option<(Instant, Task<()>)>,
}

struct Shared(Entity<LevelMeters>);

impl Global for Shared {}

/// The program's meters.
pub fn shared_meters(cx: &mut App) -> Entity<LevelMeters> {
    if let Some(shared) = cx.try_global::<Shared>() {
        return shared.0.clone();
    }
    let meters = cx.new(|_| LevelMeters::default());
    cx.set_global(Shared(meters.clone()));
    meters
}

impl LevelMeters {
    /// What the meter of `of` shows.
    pub fn reading(&self, of: &MeterOf) -> Reading {
        self.readings.get(of).copied().unwrap_or_default()
    }

    /// Takes the peaks the show thread reported.
    pub fn receive(&mut self, meters: Vec<LevelMeter>, cx: &mut Context<Self>) {
        let (now, still) = (cx.background_executor().now(), cx.reduce_motion());
        let mut changed = false;
        for LevelMeter { of, left, right, down } in meters {
            let clips = (left >= 1.0 || right >= 1.0) && !matches!(of, MeterOf::Key(_)) && !of.is_reduction();
            // What is taken away is told in dB, and shown as it was told: it rises as slowly as it falls.
            let reduces = of.is_reduction();
            let reading = self.readings.entry(of).or_default();
            for (side, peak) in reading.sides.iter_mut().zip([left, right]) {
                let share = if reduces { reduction::share_of(peak) } else { share(peak) };
                changed |= side.take(share, still || reduces, now);
            }
            changed |= clips && !reading.clipped || down != reading.down;
            reading.down = down;
            if reduces {
                changed |= reading.taken_db != left;
                reading.taken_db = left;
            }
            reading.clipped |= clips;
        }
        self.settle(changed, now, cx);
    }

    /// Takes the clip mark of `of` off.
    pub fn reset_clip(&mut self, of: &MeterOf, cx: &mut Context<Self>) {
        let clipped = self.readings.get_mut(of).is_some_and(|reading| std::mem::take(&mut reading.clipped));
        self.settle(clipped, cx.background_executor().now(), cx);
    }

    /// Another show: its busses may have the same ids, but nothing played on them yet.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        let changed = !self.readings.is_empty();
        self.readings.clear();
        self.settle(changed, cx.background_executor().now(), cx);
    }

    /// Whether it waits for something to end.
    #[cfg(test)]
    pub fn is_timing(&self) -> bool {
        self.timer.is_some()
    }

    /// After a change: forgets the meters at rest, waits for what ends next and has the meters drawn if any looks
    /// different.
    fn settle(&mut self, changed: bool, now: Instant, cx: &mut Context<Self>) {
        self.readings.retain(|_, reading| {
            reading.clipped || reading.down || !reading.sides.iter().all(Side::is_empty)
        });
        let next = self.readings.values().flat_map(|reading| &reading.sides).filter_map(Side::ends).min();
        match next {
            None => self.timer = None,
            // One that wakes too early looks again.
            Some(next) if self.timer.as_ref().is_none_or(|(at, _)| next < *at) => {
                let timer = cx.background_executor().timer(next.saturating_duration_since(now));
                let task = cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| this.end(next, cx));
                });
                self.timer = Some((next, task));
            }
            Some(_) => {}
        }
        if changed {
            cx.notify();
        }
    }

    /// The moment `at` has come: what ends with it goes.
    fn end(&mut self, at: Instant, cx: &mut Context<Self>) {
        // Its own task, which is done: dropped later, not from inside itself.
        if let Some((_, task)) = self.timer.take() {
            task.detach();
        }
        // A timer may come a little early.
        let now = cx.background_executor().now().max(at);
        let mut changed = false;
        for side in self.readings.values_mut().flat_map(|reading| &mut reading.sides) {
            changed |= side.end(now);
        }
        self.settle(changed, now, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{Subscription, TestAppContext};

    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn main() -> MeterOf {
        MeterOf::Bus("main".into())
    }

    fn meter(left: f32, right: f32) -> LevelMeter {
        LevelMeter { of: main(), left, right, down: false }
    }

    /// The meters and how often they had themselves drawn.
    fn rig(cx: &mut TestAppContext) -> (Entity<LevelMeters>, Rc<Cell<usize>>, Subscription) {
        cx.update(|cx| {
            let meters = shared_meters(cx);
            assert_eq!(meters, shared_meters(cx), "one for all windows");
            let drawn = Rc::new(Cell::new(0));
            let count = drawn.clone();
            let subscription = cx.observe(&meters, move |_, _| count.set(count.get() + 1));
            (meters, drawn, subscription)
        })
    }

    fn left(meters: &Entity<LevelMeters>, cx: &mut TestAppContext) -> f32 {
        cx.update(|cx| meters.read(cx).reading(&main()).sides[0].at(cx.background_executor().now()))
    }

    fn send(meters: &Entity<LevelMeters>, peaks: [f32; 2], cx: &mut TestAppContext) {
        meters.update(cx, |meters, cx| meters.receive(vec![meter(peaks[0], peaks[1])], cx));
    }

    #[test]
    fn the_scale_is_in_decibels_with_room_above_full_scale() {
        assert_eq!((share(0.0), share(0.0001), share(100.0)), (0.0, 0.0, 1.0));
        assert!((share(1.0) - 60.0 / 66.0).abs() < 1e-6);
        assert!((share(0.1) - 40.0 / 66.0).abs() < 1e-6);
    }

    /// A key is read as the show thread tells it: down also in silence, and never clipped.
    #[gpui_kit::test]
    fn a_key_says_whether_it_is_down(cx: &mut TestAppContext) {
        let (meters, drawn, _observed) = rig(cx);
        let key = MeterOf::Key(jq_show::CueId::new());
        let mut told = |peak: f32, down: bool| {
            let meter = LevelMeter { of: key.clone(), left: peak, right: peak, down };
            meters.update(cx, |meters, cx| meters.receive(vec![meter], cx));
            cx.executor().advance_clock(Duration::from_secs(10));
            cx.run_until_parked();
            let reading = meters.read_with(cx, |meters, _| meters.reading(&key));
            (reading.down, reading.clipped, reading == Reading::default())
        };
        assert_eq!(told(1.5, true), (true, false, false));
        assert_eq!(told(0.0, true), (true, false, false));
        assert_eq!(told(0.0, false), (false, false, true));
        assert!(drawn.get() >= 2);
    }

    /// Up at once, a moment there, then down steadily, without anything drawn for it; at the bottom it rests.
    #[gpui_kit::test]
    fn a_peak_stands_and_falls_by_itself(cx: &mut TestAppContext) {
        let (meters, drawn, _observed) = rig(cx);
        send(&meters, [0.1, 0.0], cx);
        let top = left(&meters, cx);
        assert!((top - share(0.1)).abs() < 1e-6);
        send(&meters, [0.0; 2], cx);
        cx.executor().advance_clock(STAND);
        cx.run_until_parked();
        assert!((left(&meters, cx) - top).abs() < 1e-3, "still there");
        cx.executor().advance_clock(500 * MS);
        cx.run_until_parked();
        assert!((left(&meters, cx) - (top - FALL * 0.5)).abs() < 1e-3);
        // Still below the bar: nothing to draw.
        send(&meters, [0.001, 0.0], cx);
        assert_eq!(drawn.get(), 1);
        // The line goes after its second, the bar at the bottom.
        cx.executor().advance_clock(HOLD - 600 * MS);
        cx.run_until_parked();
        assert_eq!(drawn.get(), 2);
        assert!(meters.read_with(cx, |meters, _| meters.reading(&main()).sides[0].line().is_none()));
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(drawn.get(), 3);
        meters.read_with(cx, |meters, _| {
            assert_eq!(meters.reading(&main()), Reading::default());
            assert!(meters.readings.is_empty() && !meters.is_timing(), "at rest");
        });
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert_eq!(drawn.get(), 3);
    }

    #[gpui_kit::test]
    fn the_line_keeps_the_loudest_for_a_second(cx: &mut TestAppContext) {
        let (meters, _, _observed) = rig(cx);
        let line = |cx: &mut TestAppContext| {
            meters.read_with(cx, |meters, _| meters.reading(&main()).sides[1].line())
        };
        send(&meters, [0.0, 0.5], cx);
        cx.executor().advance_clock(700 * MS);
        cx.run_until_parked();
        send(&meters, [0.0, 0.1], cx);
        assert_eq!(line(cx), Some(share(0.5)));
        send(&meters, [0.0, 0.6], cx);
        cx.executor().advance_clock(700 * MS);
        cx.run_until_parked();
        assert_eq!(line(cx), Some(share(0.6)), "a second from the louder one");
        cx.executor().advance_clock(400 * MS);
        cx.run_until_parked();
        assert_eq!(line(cx), None);
    }

    /// Full scale is marked until it is taken off, also once the meter is at rest; another show starts without.
    #[gpui_kit::test]
    fn full_scale_stays_marked(cx: &mut TestAppContext) {
        let (meters, drawn, _observed) = rig(cx);
        let clipped =
            |cx: &mut TestAppContext| meters.read_with(cx, |meters, _| meters.reading(&main()).clipped);
        send(&meters, [0.99, 0.99], cx);
        assert!(!clipped(cx));
        send(&meters, [0.2, 1.0], cx);
        send(&meters, [0.0; 2], cx);
        cx.executor().advance_clock(Duration::from_secs(20));
        cx.run_until_parked();
        assert!(clipped(cx));
        assert!(!meters.read_with(cx, |meters, _| meters.is_timing()), "a mark needs no clock");
        meters.update(cx, |meters, cx| meters.reset_clip(&main(), cx));
        assert!(!clipped(cx));
        let before = drawn.get();
        meters.update(cx, |meters, cx| meters.reset_clip(&main(), cx));
        assert_eq!(drawn.get(), before, "nothing to take off");
        send(&meters, [1.5, 0.0], cx);
        meters.update(cx, |meters, cx| meters.clear(cx));
        meters.read_with(cx, |meters, _| {
            assert_eq!(meters.reading(&main()), Reading::default());
            assert!(!meters.is_timing());
        });
    }

    /// With reduced motion a bar stands where the last report put it.
    #[gpui_kit::test]
    fn reduced_motion_keeps_the_bars_still(cx: &mut TestAppContext) {
        let (meters, _, _observed) = rig(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        for peak in [0.5, 0.1, 0.0] {
            send(&meters, [peak, 0.0], cx);
            cx.executor().advance_clock(40 * MS);
            cx.run_until_parked();
            let (shown, motion) = cx.update(|cx| {
                let now = cx.background_executor().now();
                (
                    meters.read(cx).reading(&main()).sides[0].at(now),
                    meters.read(cx).reading(&main()).sides[0].motion(now),
                )
            });
            assert_eq!((shown, motion.per_second), (share(peak), 0.0));
        }
    }
}
