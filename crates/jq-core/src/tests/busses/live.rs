//! What is done to the busses while the show runs: live levels, mutes, resets, and their meters.

use super::*;

/// Cue 1 playing on the main bus (channels 1/2) and the foyer (3/4), both saved at 0 dB.
fn playing() -> Rig {
    let cues = vec![on_busses("1", &[send("main", 0.0), send("foyer", 0.0)])];
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [0.0; 4]);
    rig
}

pub(super) fn control(rig: &mut Rig, control: Control) {
    let now = rig.now();
    rig.runner.control(control, now);
}

pub(super) fn fade_to(rig: &mut Rig, bus: &str, db: f64, fade: f64) {
    control(rig, Control::BusLevel { bus: bus.into(), db, fade, relative: false });
}

pub(super) fn to(rig: &mut Rig, bus: &str, db: f64) {
    fade_to(rig, bus, db, 0.0);
}

pub(super) fn by(rig: &mut Rig, bus: &str, db: f64) {
    control(rig, Control::BusLevel { bus: bus.into(), db, fade: 0.0, relative: true });
}

pub(super) fn mute(rig: &mut Rig, bus: &str, muted: Option<bool>) {
    control(rig, Control::BusMute { bus: bus.into(), muted });
}

pub(super) fn reset(rig: &mut Rig, bus: Option<&str>) {
    control(rig, Control::BusReset { bus: bus.map(Into::into) });
}

pub(super) fn save(rig: &mut Rig, bus: usize, db: f64) {
    edit_show(rig, |show| show.busses[bus].level_db = db);
}

/// Left of the main bus and of the foyer, as [`levels`].
pub(super) fn heard(rig: &mut Rig, ms: u64) -> [f64; 2] {
    let levels = levels(rig, ms);
    [levels[0], levels[2]]
}

/// Level (to a tenth), muted, differs: of each bus.
pub(super) fn states(rig: &Rig) -> Vec<(f64, bool, bool)> {
    let busses = rig.runner.state(rig.now()).busses;
    busses.iter().map(|b| ((b.level_db * 10.0).round() / 10.0, b.muted, b.differs)).collect()
}

/// How often the engine had no room for something since the last call.
pub(super) fn failed(rig: &mut Rig) -> usize {
    let notices = rig.runner.take_notices();
    notices.iter().filter(|notice| matches!(notice, Notice::EngineFailed { .. })).count()
}

#[test]
fn a_live_level_stands_over_the_saved_one_until_that_is_edited() {
    let mut rig = playing();
    let before = rig.runner.show().clone();
    to(&mut rig, "foyer", -10.0);
    assert_eq!(heard(&mut rig, 50), [0.0, -10.0]);
    assert_eq!(states(&rig), [(0.0, false, false), (-10.0, false, true)]);
    assert_eq!(rig.runner.show(), &before, "never saved");

    // Edits of something else, the other bus's level among it.
    edit_show(&mut rig, |show| show.name = "Else".into());
    save(&mut rig, 0, -4.0);
    edit_show(&mut rig, |show| show.busses[1].name = "Lobby".into());
    assert_eq!(heard(&mut rig, 50), [-4.0, -10.0]);
    let undo = rig.runner.show().clone();
    save(&mut rig, 1, -20.0);
    assert_eq!(heard(&mut rig, 50), [-4.0, -20.0]);
    assert_eq!(states(&rig)[1], (-20.0, false, false));
    let redo = rig.runner.show().clone();
    // Undo and redo edit it as well.
    to(&mut rig, "foyer", -10.0);
    rig.runner.set_show(undo);
    assert_eq!(heard(&mut rig, 50), [-4.0, 0.0]);
    to(&mut rig, "foyer", -10.0);
    assert_eq!(heard(&mut rig, 50), [-4.0, -10.0]);
    rig.runner.set_show(redo);
    assert_eq!(heard(&mut rig, 50), [-4.0, -20.0]);
    // Set to what it is saved at: the same as editing it.
    to(&mut rig, "foyer", -10.0);
    rig.runner.follow_saved_level("foyer");
    assert_eq!(heard(&mut rig, 50), [-4.0, -20.0]);
    assert_eq!(states(&rig)[1], (-20.0, false, false));
}

#[test]
fn live_levels_keep_within_the_limits_and_steps_go_from_the_target() {
    let mut rig = playing();
    to(&mut rig, "main", 30.0);
    to(&mut rig, "foyer", -80.0);
    assert_eq!(heard(&mut rig, 50), [6.0, OFF]);
    assert_eq!(states(&rig), [(6.0, false, true), (SILENCE_DB, false, true)]);
    by(&mut rig, "foyer", 3.0);
    by(&mut rig, "main", 1.0);
    assert_eq!(heard(&mut rig, 50), [6.0, -57.0], "from silence it starts at the minimum");
    by(&mut rig, "foyer", -3.0);
    assert_eq!(heard(&mut rig, 50), [6.0, OFF]);

    // New limits hold for live levels, and undoing them brings these back.
    to(&mut rig, "foyer", -10.0);
    rig.run(50);
    let undo = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.level_limits.max_db = 2.0);
    assert_eq!(heard(&mut rig, 50), [2.0, -10.0]);
    assert_eq!(states(&rig)[0], (2.0, false, true));
    rig.runner.set_show(undo);
    assert_eq!(heard(&mut rig, 50), [6.0, -10.0]);
    // Limits that take the saved level along are no edit of it: nothing gets louder.
    save(&mut rig, 0, 6.0);
    to(&mut rig, "main", -30.0);
    let undo = rig.runner.show().clone();
    edit_show(&mut rig, |show| {
        let new = LevelLimits { max_db: 1.0, min_db: -60.0 };
        show.clamp_levels(show.level_limits, new);
        show.level_limits = new;
        assert_eq!(show.busses[0].level_db, 1.0);
    });
    assert_eq!(heard(&mut rig, 50), [-30.0, -10.0]);
    rig.runner.set_show(undo);
    assert_eq!(heard(&mut rig, 50), [-30.0, -10.0]);

    // During a fade a step goes on from where it is going.
    fade_to(&mut rig, "main", -20.0, 10.0);
    rig.run(50);
    by(&mut rig, "main", 5.0);
    assert_eq!(heard(&mut rig, 50)[0], -15.0);
}

#[test]
fn values_that_are_no_level_and_unknown_busses_change_nothing() {
    let mut rig = playing();
    to(&mut rig, "main", -5.0);
    rig.run(50);
    for db in [f64::NAN, f64::INFINITY] {
        to(&mut rig, "main", db);
        by(&mut rig, "main", db);
    }
    by(&mut rig, "main", f64::NEG_INFINITY);
    to(&mut rig, "nowhere", -5.0);
    mute(&mut rig, "nowhere", None);
    reset(&mut rig, Some("nowhere"));
    assert_eq!(heard(&mut rig, 50), [-5.0, 0.0]);
    for fade in [f64::NAN, f64::INFINITY, -1.0] {
        by(&mut rig, "main", -1.0);
        fade_to(&mut rig, "foyer", -3.0, fade);
    }
    assert_eq!(heard(&mut rig, 50), [-8.0, -3.0]);
    to(&mut rig, "main", f64::NEG_INFINITY);
    assert_eq!(heard(&mut rig, 50), [OFF, -3.0]);
    assert_eq!(failed(&mut rig), 0);
}

#[test]
fn a_bus_that_comes_back_starts_at_its_saved_level() {
    let mut rig = playing();
    to(&mut rig, "foyer", -10.0);
    mute(&mut rig, "foyer", Some(true));
    assert_eq!(heard(&mut rig, 50), [0.0, OFF]);
    let undo = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.busses.truncate(1));
    assert_eq!(states(&rig), [(0.0, false, false)]);
    rig.runner.set_show(undo);
    assert_eq!(heard(&mut rig, 100), [0.0, 0.0]);
    assert_eq!(states(&rig), [(0.0, false, false); 2]);
}

#[test]
fn a_mute_leaves_the_fader_alone_and_a_reset_takes_both_back() {
    let mut rig = playing();
    fade_to(&mut rig, "main", -20.0, 0.2);
    mute(&mut rig, "main", None);
    assert_eq!(heard(&mut rig, 50), [OFF, 0.0]);
    let (level, muted, _) = states(&rig)[0];
    assert!(muted && level < 0.0 && level > -20.0, "{level}");
    rig.run(200);
    assert_eq!(states(&rig)[0], (-20.0, true, true));
    mute(&mut rig, "main", None);
    assert_eq!(heard(&mut rig, 50), [-20.0, 0.0]);
    mute(&mut rig, "main", Some(false));
    assert_eq!(heard(&mut rig, 50), [-20.0, 0.0]);

    mute(&mut rig, "main", Some(true));
    to(&mut rig, "foyer", -6.0);
    rig.run(50);
    reset(&mut rig, Some("main"));
    let steps: Vec<f32> = rig.render(40).chunks(4).map(|frame| frame[0]).collect();
    assert!(steps.windows(2).all(|s| s[1] >= s[0] && s[1] - s[0] < 0.06), "smoothly: {steps:?}");
    assert_eq!(heard(&mut rig, 50), [0.0, -6.0]);
    reset(&mut rig, None);
    assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
    assert_eq!(states(&rig), [(0.0, false, false); 2]);
}

/// The level in the state is the one heard, all along a fade, one that starts in the middle of another too.
#[test]
fn a_fade_takes_its_time_and_its_level_is_known() {
    let mut rig = playing();
    fade_to(&mut rig, "main", SILENCE_DB, 0.4);
    let mut last = 0.1;
    for step in 0..60 {
        if step == 20 {
            fade_to(&mut rig, "main", 6.0, 0.3);
        }
        let heard = levels(&mut rig, 10)[0];
        let (level, _, differs) = states(&rig)[0];
        // (What is heard is of the frame before, up to 0.6 dB away in these fades.)
        assert!((heard - level).abs() < 1.0, "step {step}: heard {heard}, told {level}");
        assert!(differs && if step <= 20 { level <= last } else { level >= last }, "step {step}");
        last = level;
        assert_eq!(rig.runner.is_lively(), step < 50, "step {step}");
    }
    assert_eq!(states(&rig)[0], (6.0, false, true));
    // To where it is saved: it differs until it is there, then the state stands still.
    fade_to(&mut rig, "main", 0.0, 0.1);
    rig.run(50);
    assert!(states(&rig)[0].2);
    rig.run(60);
    assert_eq!(states(&rig)[0], (0.0, false, false));
    let at_rest = rig.runner.state(rig.now()).busses;
    rig.run(50);
    assert_eq!(rig.runner.state(rig.now()).busses, at_rest);
}

#[test]
fn an_edit_ends_a_fade_and_limits_shorten_its_way_only() {
    let mut rig = playing();
    fade_to(&mut rig, "main", 6.0, 0.2);
    rig.run(50);
    // The same level saved as the fade goes to.
    save(&mut rig, 0, 6.0);
    assert_eq!(heard(&mut rig, 50)[0], 6.0);
    assert_eq!(states(&rig)[0], (6.0, false, false));

    fade_to(&mut rig, "foyer", 6.0, 0.2);
    rig.run(50);
    edit_show(&mut rig, |show| show.level_limits.max_db = 4.0);
    let (level, ..) = states(&rig)[1];
    assert!(level > 0.0 && level < 4.0, "{level}");
    assert_eq!(heard(&mut rig, 50)[0], 4.0);
    assert!(states(&rig)[1].0 < 4.0, "still on its way");
    assert_eq!(heard(&mut rig, 130)[1], 4.0);
    // On its way down from above the new maximum: never above that.
    fade_to(&mut rig, "foyer", -40.0, 10.0);
    rig.run(50);
    edit_show(&mut rig, |show| show.level_limits.max_db = 1.0);
    let max = FILE * db_to_gain(1.0) + 1e-6;
    assert!(rig.render(100).chunks(4).all(|frame| frame[2] <= max));
    assert!(states(&rig)[1].2);
}

/// A fader dragged: however many moves come between two ticks, the engine gets the last one.
#[test]
fn many_moves_are_one_command() {
    let mut rig = playing();
    for i in 0..20_000 {
        to(&mut rig, "main", -f64::from(i % 50));
        mute(&mut rig, "foyer", None);
    }
    to(&mut rig, "main", -7.0);
    assert_eq!(heard(&mut rig, 50), [-7.0, 0.0]);
    assert_eq!(failed(&mut rig), 0, "the queue has 1024 places");
    // What comes after them finds them done, without a tick between.
    to(&mut rig, "main", SILENCE_DB);
    rig.act(Action::RestartCue(id_of(&rig, "1")));
    to(&mut rig, "foyer", SILENCE_DB);
    rig.act(Action::RestartCue(id_of(&rig, "1")));
    assert_eq!(unheard(&mut rig), [("1".to_owned(), 0)]);
}

#[test]
fn a_full_queue_heals() {
    let mut rig = playing();
    let id = id_of(&rig, "1");
    // The device stands still, and cues fill the queue.
    (0..3000).for_each(|i| rig.act(if i % 2 == 0 { Action::PauseCue(id) } else { Action::ResumeCue(id) }));
    rig.runner.take_notices();
    to(&mut rig, "main", -9.0);
    fade_to(&mut rig, "foyer", -12.0, 0.1);
    let now = rig.now();
    (0..5).for_each(|_| rig.runner.tick(now));
    assert_eq!(failed(&mut rig), 1, "said once");
    assert_eq!(states(&rig)[1], (0.0, false, true), "where it still stands");
    rig.act(Action::ResumeCue(id));
    rig.run(200);
    rig.act(Action::ResumeCue(id));
    assert_eq!(heard(&mut rig, 50), [-9.0, -12.0]);
}

#[test]
fn only_a_show_reset_resets_the_busses() {
    let mut rig = playing();
    to(&mut rig, "main", -9.0);
    mute(&mut rig, "foyer", Some(true));
    rig.run(50);
    let live = [(-9.0, false, true), (0.0, true, false)];
    for action in [Action::StopAll, Action::FadeAll, Action::Panic, Action::Panic] {
        rig.act(action);
        rig.run(50);
        assert_eq!(states(&rig), live, "{action:?}");
    }
    rig.act(Action::SetPlayhead(id_of(&rig, "1")));
    rig.act(Action::Go);
    assert_eq!(heard(&mut rig, 50), [-9.0, OFF]);
    rig.act(Action::ResetShow);
    assert_eq!(states(&rig), [(0.0, false, false); 2]);
    // The end of the cue is not let through by opening the muted bus.
    assert!(rig.render(100).chunks(4).all(|frame| frame[2] == 0.0 && frame[0] <= FILE * db_to_gain(-8.9)));
    rig.act(Action::Go);
    assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
    // A GO right after it does not wait either.
    mute(&mut rig, "foyer", Some(true));
    rig.run(50);
    let mut other = on_busses("2", &[send("main", 0.0), send("foyer", 0.0)]);
    other.others = None;
    edit_show(&mut rig, |show| show.cues.push(other));
    rig.act(Action::ResetShow);
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    assert_eq!(heard(&mut rig, 50), [0.0, 0.0]);
}

/// A bus counts as silent by where it goes, unless it is on its way.
#[test]
fn a_cue_on_a_bus_in_a_fade_is_heard() {
    let mut rig = playing();
    let restart = |rig: &mut Rig| {
        rig.act(Action::RestartCue(id_of(rig, "1")));
        rig.run(20);
        unheard(rig).len()
    };
    to(&mut rig, "foyer", SILENCE_DB);
    mute(&mut rig, "main", Some(true));
    assert_eq!(restart(&mut rig), 1);
    fade_to(&mut rig, "foyer", 0.0, 1.0);
    assert_eq!(restart(&mut rig), 0, "on its way up");
    rig.run(1000);
    fade_to(&mut rig, "foyer", SILENCE_DB, 1.0);
    assert_eq!(restart(&mut rig), 0, "heard for a while yet");
    rig.run(1000);
    assert_eq!(restart(&mut rig), 1);
}

#[test]
fn a_reopened_device_goes_on_with_the_live_levels() {
    let old_rig = || {
        let mut rig = playing();
        edit_show(&mut rig, |show| show.busses.push(Bus::new("side", "Side")));
        to(&mut rig, "main", -7.0);
        mute(&mut rig, "side", Some(true));
        fade_to(&mut rig, "foyer", -40.0, 1.0);
        rig.act(Action::StopAll);
        rig.run(500);
        rig
    };
    let reopen = |old: &mut Rig, show: Show| {
        let mut new = rig_with(show, old.runner.settings().clone(), 4);
        old.runner.carry_over(&mut new.runner);
        new.act(Action::SetPlayhead(id_of(&new, "1")));
        new
    };
    let mut old = old_rig();
    let at = states(&old)[1].0;
    assert!(at < -5.0 && at > -35.0, "{at}");
    let show = old.runner.show().clone();
    let mut new = reopen(&mut old, show);
    let carried = states(&new);
    assert_eq!((carried[0], carried[2]), ((-7.0, false, true), (0.0, true, false)));
    assert!((carried[1].0 - at).abs() < 0.2 && carried[1].2, "{carried:?}");
    new.act(Action::Go);
    let first = new.render(10);
    assert!((first[0] / FILE - db_to_gain(-7.0)).abs() < 1e-6, "from the first sample");
    assert!((f64::from(first[2] / FILE) - f64::from(db_to_gain(at as f32))).abs() < 0.01);
    assert!(states(&new)[1].0 > -39.0);
    assert_eq!(heard(&mut new, 510), [-7.0, -40.0], "in the time it had left");

    // Another show has busses with the same ids.
    let mut old = old_rig();
    let show = Show { id: Show::default().id, ..old.runner.show().clone() };
    let mut new = reopen(&mut old, show);
    assert_eq!(states(&new), [(0.0, false, false); 3]);
    new.act(Action::Go);
    assert_eq!(heard(&mut new, 50), [0.0, 0.0]);
}

/// The busses' meters taken: left and right in dB, rounded.
fn meters(rig: &mut Rig) -> Vec<(String, f64, f64)> {
    let db = |s: f32| if s == 0.0 { OFF } else { (20.0 * f64::from(s / FILE).log10()).round() };
    let of_bus = |m: LevelMeter| match m.of {
        MeterOf::Bus(bus) => Some((bus, db(m.left), db(m.right))),
        MeterOf::Channel(_) => None,
    };
    rig.runner.take_meters().into_iter().filter_map(of_bus).collect()
}

fn meter(bus: &str, db: f64) -> (String, f64, f64) {
    (bus.into(), db, db)
}

/// The device's channels are metered behind the matrix and its levels; a replaced engine takes theirs down.
#[test]
fn channels_are_metered_as_they_go_out() {
    let mut rig = playing();
    let channels = |rig: &mut Rig| -> Vec<(usize, f64)> {
        let db = |s: f32| if s == 0.0 { OFF } else { (20.0 * f64::from(s / FILE).log10()).round() };
        let of_channel = |m: LevelMeter| match m.of {
            MeterOf::Channel(channel) => Some((channel, db(m.left))),
            MeterOf::Bus(_) => None,
        };
        rig.runner.take_meters().into_iter().filter_map(of_channel).collect()
    };
    let mut settings = rig.runner.settings().clone();
    settings.output_levels = OutputLevels { overall: -3.0, channels: [(2, -6.0)].into() };
    rig.runner.set_settings(settings);
    rig.run(50);
    channels(&mut rig);
    rig.run(20);
    let now = channels(&mut rig);
    assert_eq!(now[..2], [(1, -3.0), (2, -9.0)], "{now:?}");
    let mut next = rig_with(rig.runner.show().clone(), LocalSettings::default(), 4);
    rig.runner.carry_over(&mut next.runner);
    let ended = channels(&mut next);
    assert!(ended.len() == now.len() && ended.iter().all(|(_, db)| *db == OFF), "{ended:?}");
}

#[test]
fn meters_go_by_the_bus_and_end_at_zero() {
    let mut rig = playing();
    to(&mut rig, "foyer", -12.0);
    rig.run(50);
    meters(&mut rig);
    assert!(!rig.runner.has_meters());
    rig.run(10);
    assert_eq!(meters(&mut rig), [meter("main", 0.0), meter("foyer", -12.0)]);
    // Taken late: the loudest, then the end.
    to(&mut rig, "foyer", -20.0);
    rig.run(50);
    rig.act(Action::StopAll);
    rig.run(50);
    assert!(rig.active().is_empty() && rig.runner.is_metering());
    let sorted = |mut meters: Vec<(String, f64, f64)>| {
        meters.sort_by(|a, b| a.0.cmp(&b.0));
        meters
    };
    let late = sorted(meters(&mut rig));
    assert_eq!(late[1], meter("main", 0.0));
    assert!(late[0].1 > -20.0 && late[0].1 <= -12.0, "{late:?}");
    assert_eq!(sorted(meters(&mut rig)), [meter("foyer", OFF), meter("main", OFF)]);
    assert!(!rig.runner.is_metering() && meters(&mut rig).is_empty());
}

#[test]
fn a_removed_bus_and_a_replaced_engine_leave_no_meter_up() {
    let mut rig = playing();
    meters(&mut rig);
    let whole = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.busses.truncate(1));
    assert_eq!(meters(&mut rig), [meter("foyer", OFF)]);
    rig.run(100);
    assert!(meters(&mut rig).iter().all(|(bus, ..)| bus == "main"));
    // A new bus in the old one's slot has its own meter.
    edit_show(&mut rig, |show| show.busses.push(Bus::new("new", "New")));
    rig.run(50);
    assert!(meters(&mut rig).iter().all(|(bus, ..)| bus == "main"), "nothing plays there");
    set_sends(&mut rig, 0, vec![send("new", 0.0)]);
    rig.run(100);
    let mut last = Vec::new();
    while !rig.runner.take_meters().is_empty() {}
    rig.run(10);
    last.extend(meters(&mut rig));
    assert_eq!(last, [meter("new", 0.0)]);

    let mut next = rig_with(whole, LocalSettings::default(), 4);
    rig.runner.carry_over(&mut next.runner);
    assert_eq!(meters(&mut next), [meter("new", OFF)]);
    assert!(!next.runner.is_metering());
    next.act(Action::Go);
    next.run(50);
    meters(&mut next);
    assert_eq!(next.runner.end_meters().len(), 4, "two busses, two channels");
    assert!(next.runner.end_meters().is_empty());
}
