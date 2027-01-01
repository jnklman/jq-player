//! Timecode of the one beside: it sends the same, whatever its own clock shows.

use super::super::timecode::{clock, sent, timecode_cue, with_timecode};
use super::*;

const HOUR: f64 = 3600.0;

impl Pair {
    #[track_caller]
    fn sends_the_same(&self, number: &str) {
        let (lead, beside) = (sent(&self.lead).expect("sent"), sent(&self.beside).expect("sent beside"));
        assert_eq!((lead.0.as_str(), beside.0.as_str()), (number, number));
        // (What is done comes 30 ms later.)
        assert!((lead.1 - beside.1).abs() < 0.06, "{}, not {}", beside.1, lead.1);
    }

    /// The one beside leads from now on.
    fn takes_over(&mut self) {
        self.beside.runner.hold_messages(false);
    }
}

#[test]
fn it_joins_in_a_later_pass() {
    let looped = with_timecode(counted("1", 9), OnPass::RunOn);
    let mut pair = Pair::deaf(vec![looped, timecode_cue("2", "10:00:00:00", Some(2.0))]);
    pair.act(Action::Go);
    pair.run(2300);
    pair.act(Action::Go);
    pair.run(300);
    pair.joins(300);
    pair.sends_the_same("2");
    pair.goes_on(2000);
    pair.sends_the_same("1");
    let (_, now) = sent(&pair.beside).unwrap();
    assert!(now > HOUR + 4.5, "{now}");
}

/// The time of day is that of the computer in control, also for what starts later.
#[test]
fn it_goes_by_the_time_of_the_other() {
    let cues = vec![timecode_cue("1", "time_of_day", None), timecode_cue("2", "time_of_day", None)];
    for rate in [FrameRate::F25, FrameRate::F23_976, FrameRate::F29_97Drop] {
        let show = Show { cues: cues.clone(), timecode_rate: rate, ..Show::default() };
        let mut pair = Pair::with(show, Way::Constant(30));
        pair.reports = Some(250);
        pair.beside.runner.hold_messages(true);
        clock(&mut pair.lead, 12.0 * HOUR);
        // Seven minutes and a time zone off.
        clock(&mut pair.beside, 13.0 * HOUR - 420.0);
        pair.run(500);
        pair.act(Action::Go);
        pair.run(1000);
        pair.sends_the_same("1");
        pair.act(Action::Go);
        pair.run(1000);
        pair.sends_the_same("2");
        // In control it goes on as it did, and what is started from then on goes by its own clock.
        pair.takes_over();
        let (_, before) = sent(&pair.beside).unwrap();
        pair.beside.run(1000);
        let (_, after) = sent(&pair.beside).unwrap();
        assert!((after - before - 1.0).abs() < 0.03, "{before}, {after}");
        pair.beside.act(Action::StopAll);
        pair.beside.run(50);
        go_on(&mut pair.beside, "1");
        pair.beside.run(100);
        let (_, own) = sent(&pair.beside).unwrap();
        // (One that drifts begins with the address of the time.)
        let drifts = if rate.stays_with_the_clock() { 1.0 } else { 1.0 / 1.001 };
        let time = f64::from(pair.beside.ms as u32) / 1000.0 + 13.0 * HOUR - 420.0;
        assert!((own * drifts - time).abs() < 0.1, "{}: {own}, not {time}", rate.name());
    }
}

/// Which one sends is told, whatever came first here.
#[test]
fn the_order_is_that_of_the_other() {
    let cues = vec![timecode_cue("1", "01:00:00:00", None), timecode_cue("2", "02:00:00:00", None)];
    let mut pair = Pair::deaf(cues);
    pair.act(Action::Go);
    go_on(&mut pair.beside, "2");
    pair.run(400);
    pair.act(Action::Go);
    go_on(&mut pair.beside, "1");
    pair.run(200);
    assert_eq!(sent(&pair.beside).unwrap().0, "1");
    pair.joins(200);
    pair.sends_the_same("2");
}
