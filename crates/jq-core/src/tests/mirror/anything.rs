//! Anything the operator can do, in any order, to random shows of cues of every kind: the one beside comes to the same.

use super::cue_storm::{Dice, know_all_lengths};
use super::*;

/// The two may differ for so long while something is on its way or about to end.
const SETTLES: u64 = 250;
/// While nothing is done, no difference lasts longer: two reports that find it, on their way.
pub(super) const REPAIRED: u64 = 650;

/// How a show went.
#[derive(Debug, PartialEq)]
enum Course {
    Alike,
    /// Something was repaired though nothing had come to its end on one of the two only when a command came. So it is where a
    /// cue of the show leaves a loop just as its pass ends: the two may do that a pass apart.
    Unexplained,
}

/// More that depends on what has been before: orders drawn, repeats, holding, stopwatches, pages, relative levels.
fn enriched(mut show: Show, dice: &mut Dice) -> Show {
    let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    let mut enrich = |cue: &mut Cue| {
        if let CueKind::Playlist(list) = &mut cue.kind {
            list.shuffle = dice.pick(&[Shuffle::Off, Shuffle::PerStart, Shuffle::PerPass]);
        }
        if dice.one_in(6) {
            cue.repeat = dice.pick(&[Repeat::Times(2), Repeat::Times(3), Repeat::Forever]);
        }
        cue.release_trigger = dice.one_in(6);
    };
    show.cues.iter_mut().for_each(|cue| cue.visit_mut(&mut enrich));
    show.cues.iter_mut().for_each(Cue::settle_own_cues);
    let watch = |id: &str| Stopwatch { id: id.into(), name: id.into(), countdown: None };
    show.stopwatches = vec![watch("a"), watch("b")];
    let act = StopwatchCue { stopwatch: Some("a".into()), action: StopwatchAction::Start };
    show.cues.push(control("watch", CueKind::Stopwatch(act)));
    for page in 0..3 {
        let mut made = BoardPage::new(format!("{page}"));
        let cells: Vec<_> = made.cells().take(3).collect();
        for (i, cell) in cells.into_iter().enumerate() {
            let mut cue = sound(&format!("B{page}.{i}"), &format!("len{}.wav", 200 + 100 * i));
            cue.second_trigger = dice.pick(&[SecondTrigger::Stop, SecondTrigger::Restart]);
            cue.release_trigger = dice.one_in(3);
            if let CueKind::Sound(sound) = &mut cue.kind
                && dice.one_in(3)
            {
                sound.marks = vec![dice.trigger(&ids)];
            }
            cue.settle_own_cues();
            made.buttons.push(BoardButton::own(cell, cue));
        }
        show.soundboard.push(made);
    }
    show
}

pub(super) fn act(pair: &mut Pair, dice: &mut Dice, shows: &mut Vec<Show>) {
    let show = pair.lead.runner.show().clone();
    let ids: Vec<CueId> = show.all().iter().map(|cue| cue.id).collect();
    let (cue, page) = (dice.pick(&ids), dice.pick(&show.soundboard).id);
    let (fade, ms) = (dice.secs(0.5), dice.roll(2500) as u64);
    let relative = dice.one_in(2);
    let running: Vec<CueId> =
        pair.lead.runner.state(pair.lead.now()).active.iter().map(|active| active.cue).collect();
    // Mostly something that runs.
    let on = if running.is_empty() || dice.one_in(4) { cue } else { dice.pick(&running) };
    let bus = dice.pick(&["main", "aux"]).to_owned();
    let effect = EffectRef::first(dice.pick(&[EffectType::Eq, EffectType::Delay, EffectType::Reverb]));
    let to = match dice.roll(3) {
        0 => EffectTo::On(dice.pick(&[None, Some(true), Some(false)])),
        _ => EffectTo::Value { value: EffectValue::Wet, to: 0.2, relative },
    };
    let position = dice.pick(&[
        PositionTo::Absolute { secs: fade },
        PositionTo::Relative { secs: 0.1 },
        PositionTo::Relative { secs: -0.1 },
        PositionTo::NextMark,
        PositionTo::PreviousMark,
        PositionTo::Mark { index: 1 },
    ]);
    let action = dice.pick(&[
        StopwatchAction::Start,
        StopwatchAction::Stop,
        StopwatchAction::Reset,
        StopwatchAction::Restart,
    ]);
    let watch = dice.pick(&["a", "b"]).to_owned();
    let actions = [
        Action::StopAll,
        Action::FadeAll,
        Action::Panic,
        Action::Oops,
        Action::ResetShow,
        Action::FadeBoard,
        Action::StopBoard,
        Action::OpenPage(page),
        Action::PageNext,
        Action::PagePrev,
        Action::PlayheadNext,
        Action::PlayheadPrev,
        Action::SceneNext,
        Action::ScenePrev,
        Action::PlayheadToRunning,
        Action::GoCue(cue),
        Action::StartAt(cue, ms),
        Action::LoadAt(cue, ms),
        Action::StopCue(on),
        Action::FadeCue(on),
        Action::KeepCue(on),
        Action::JumpBack(on),
        Action::JumpForward(on),
        Action::JumpEnd(on),
        Action::NextItem(on),
        Action::NextItem(on),
        Action::PauseCue(on),
        Action::ResumeCue(on),
        Action::TogglePauseCue(on),
        Action::PauseAll,
        Action::ResumeAll,
        Action::TogglePauseAll,
        Action::RestartCue(on),
        Action::ExitLoopCue(on),
        Action::ExitLoopCue(on),
        Action::ReleaseCue(on),
        Action::CancelFollow(on),
        Action::Preview(cue),
        Action::VolumeUp(on),
        Action::VolumeDown(on),
        Action::PanLeft(on),
        Action::PanRight(on),
        Action::RateUp(on),
        Action::RateDown(on),
        Action::StartCue(on),
        Action::StartCue(cue),
    ];
    let controls = [
        Control::Volume { cue: on, db: -3.0, fade, relative },
        Control::Pan { cue: on, pan: 0.2, fade, relative },
        Control::Rate {
            cue: on,
            rate: Some(if relative { 5.0 } else { 105.0 }),
            transpose: Some(1.0),
            relative,
            fade,
        },
        Control::Position { cue: on, to: position },
        Control::Reset { cue: on, fade },
        Control::FadeCue { cue: on, time: fade },
        Control::FadeAll { time: fade },
        Control::Stopwatch { watch, action },
        Control::BusLevel { bus: bus.clone(), db: -4.0, fade, relative },
        Control::BusMute { bus: bus.clone(), muted: None },
        Control::BusReset { bus: Some(bus.clone()) },
        Control::CueEffect { cue: on, effect, to, fade },
        Control::BusEffect { bus, effect, to, fade },
    ];
    match dice.roll(40) {
        0..=16 => pair.act(dice.pick(&actions)),
        17..=22 => pair.control(dice.pick(&controls)),
        23..=25 => pair.act(Action::StartCue(cue)),
        26 | 27 => pair.act(Action::SetPlayhead(cue)),
        28 => {
            let edited = dice.edited(show.clone());
            shows.push(show);
            pair.set_show(edited);
        }
        29 => {
            // Undone.
            if let Some(show) = shows.pop() {
                pair.set_show(show);
            }
        }
        _ => pair.act(Action::Go),
    }
}

/// Two with a random show, whose lengths are known.
pub(super) fn pair(seed: u64, dice: &mut Dice, way: Way, effects: bool) -> Pair {
    let show = if effects {
        long_run::show(&mut long_run::Dice::new(seed))
    } else {
        let cues = 3 + dice.roll(10);
        dice.show(cues, 2)
    };
    let mut show = enriched(show, dice);
    if seed % 3 != 0 {
        show = super::super::timecode::sprinkled(show, seed);
    }
    if effects {
        show.busses.push(Bus::new("aux", "aux"));
    }
    let mut pair = Pair::with(show, way);
    pair.loads_at_once = true;
    [&mut pair.lead, &mut pair.beside].into_iter().for_each(know_all_lengths);
    // Of the first alone: the other is told what came of a GO.
    let go_resets_at_end = seed / 16 % 2 == 1;
    let settings = LocalSettings { go_resets_at_end, ..pair.lead.runner.settings().clone() };
    pair.lead.runner.set_settings(settings);
    // (The seeds say as well how long the way takes, by fours.)
    pair.ppm = [0.0, 100.0, -500.0, 1000.0][(seed / 4 % 4) as usize];
    pair
}

/// Does anything to a show of `seed`, `turns` times, and leaves it alone for a while now and then: no difference may last
/// for long then. Without a reason, they may not even come apart, unless the second has a clock of its own (`clocks`) and
/// follows the first by it: it then no longer does all just as much later, and may be at a follow point before the
/// command that came first there.
fn course(seed: u64, turns: usize, way: Way, (effects, clocks): (bool, bool)) -> Result<Course, String> {
    let constant = matches!(way, Way::Constant(_));
    let steady = constant && !clocks;
    let mut dice = Dice::new(seed);
    let mut pair = pair(seed, &mut dice, way, effects);
    (pair.watched, pair.reports) = (true, Some(250));
    if !clocks {
        pair.ppm = 0.0;
        pair.beside.runner.follow_nobody();
    }
    let (mut shows, mut since, mut unlike, mut raced) = (Vec::new(), None, repair::Unlike::default(), false);
    for turn in 0..turns {
        act(&mut pair, &mut dice, &mut shows);
        // Now and then one after the other, or long after, else with some time between.
        let rests = dice.one_in(10);
        let ms = match dice.roll(5) {
            _ if rests => 2 * REPAIRED,
            0 => 0,
            _ => 10 * dice.roll(60) as u64,
        };
        for _ in 0..ms / 10 {
            pair.run(10);
            raced |= pair.raced.is_some();
            if let Some((told, missed)) = pair.missed.pop()
                && pair.raced.is_none()
                && steady
            {
                return Err(format!("{seed}, turn {turn}: missed {missed:?} of {told:?}"));
            }
            if pair.lead.ms.is_multiple_of(50) {
                if pair.apart().iter().all(Vec::is_empty) {
                    since = None;
                    pair.raced = pair.raced.filter(|raced| raced + 1000 > pair.lead.ms);
                } else if pair.lead.ms - *since.get_or_insert(pair.lead.ms) >= SETTLES && steady && !raced {
                    return Err(differs(seed, turn, &mut pair));
                }
            }
            if rests && unlike.lasts(&mut pair, REPAIRED) {
                return Err(differs(seed, turn, &mut pair));
            }
        }
        unlike = repair::Unlike::default();
        pair.lead.runner.take_notices();
        pair.beside.runner.take_notices();
    }
    let repaired = pair.repaired();
    if constant && !raced && !repaired.is_empty() {
        return Ok(Course::Unexplained);
    }
    Ok(Course::Alike)
}

fn differs(seed: u64, turn: usize, pair: &mut Pair) -> String {
    let unlike = pair.unlike();
    let [first, other] = pair.apart();
    let last: Vec<_> = pair.told.iter().rev().take(5).rev().collect();
    let at = pair.lead.ms;
    let compared: Vec<_> = pair.compared.iter().rev().take(4).map(|compared| &compared.repairs).collect();
    format!(
        "{seed}, turn {turn} at {at}: {unlike:?}\n repaired {compared:?}\n first {first:?}\n other {other:?}\n told {last:?}"
    )
}

fn way(seed: u64) -> Way {
    match seed % 4 {
        0 => Way::Constant(0),
        1 => Way::Constant(30),
        2 => Way::Bursts,
        _ => Way::Jitter(fastrand::Rng::with_seed(seed)),
    }
}

/// Plays the shows of `seeds`, over all kinds of ways, some at once.
fn play(seeds: std::ops::Range<u64>, turns: usize, effects: bool, clocks: bool) {
    let count = seeds.end - seeds.start;
    let next = std::sync::atomic::AtomicU64::new(seeds.start);
    let some = || {
        let (mut unexplained, mut wrong) = (Vec::new(), Vec::new());
        loop {
            let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if seed >= seeds.end {
                return (unexplained, wrong);
            }
            match course(seed, turns, way(seed), (effects, clocks)) {
                Ok(Course::Alike) => {}
                Ok(Course::Unexplained) => unexplained.push(seed),
                Err(why) => wrong.push(why),
            }
        }
    };
    let (mut unexplained, mut wrong) = (Vec::new(), Vec::new());
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..6).map(|_| scope.spawn(some)).collect();
        for thread in threads {
            let (more, others) = thread.join().unwrap();
            unexplained.extend(more);
            wrong.extend(others);
        }
    });
    println!("{unexplained:?} repaired without a reason, {} wrong, of {count}", wrong.len());
    assert!(wrong.is_empty(), "{} of {count}:\n{}", wrong.len(), wrong.join("\n\n"));
    let one_in = if clocks { 20 } else { 500 };
    assert!(unexplained.len() as u64 * one_in <= count, "{unexplained:?} of {count}");
}

#[test]
fn whatever_is_done_comes_to_the_same_beside() {
    play(0..60, 40, false, false);
}

#[test]
fn whatever_is_done_to_effects_comes_to_the_same_beside() {
    play(0..20, 40, true, false);
}

#[test]
fn whatever_is_done_comes_to_the_same_by_another_clock() {
    play(0..60, 40, false, true);
    play(0..20, 40, true, true);
}

#[test]
#[ignore = "takes minutes"]
fn whatever_is_done_for_long_comes_to_the_same_beside() {
    play(1000..5000, 60, false, false);
}

#[test]
#[ignore = "takes minutes"]
fn whatever_is_done_to_effects_for_long_comes_to_the_same_beside() {
    play(1000..2000, 60, true, false);
}

#[test]
#[ignore = "takes minutes"]
fn whatever_is_done_for_long_comes_to_the_same_by_another_clock() {
    play(1000..5000, 60, false, true);
    play(1000..2000, 60, true, true);
}

/// Single shows a longer test has found, in each of the ways they are played: `SEEDS=1953,1890 cargo test -p jq-core replay --
/// --ignored --nocapture`.
#[test]
#[ignore = "for the seeds in the environment"]
fn replay() {
    let seeds = std::env::var("SEEDS").unwrap_or_default();
    for seed in seeds.split(',').filter_map(|seed| seed.trim().parse().ok()) {
        for (effects, clocks) in [(false, false), (true, false), (false, true), (true, true)] {
            let went = course(seed, 60, way(seed), (effects, clocks));
            println!("{seed}, effects {effects}, another clock {clocks}: {went:?}");
        }
    }
}
