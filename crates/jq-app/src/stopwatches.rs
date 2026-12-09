//! The show's stopwatches as the header, the stopwatches panel and the stopwatches dialog show them
//! (`app/src/lib/stopwatches.ts`, the constants and naming of `StopwatchesDialog.svelte`). They run in the backend;
//! the UI only shows their times and sends start, stop, restart and reset.

use jq_backend::backend::Request;
use jq_show::StopwatchAction;

use crate::format::{countdown, watch_time};
use crate::i18n::t;
use crate::model::{RunState, View};
use crate::store::Store;

/// Longest countdown, as the backend allows (100 h).
pub const MAX_COUNTDOWN: f64 = 360_000.0;
/// Start time of a new countdown: 15 minutes, an interval.
pub const DEFAULT_COUNTDOWN: f64 = 900.0;

/// `WatchView`: a stopwatch as the header and the panel show it.
#[derive(Debug, PartialEq)]
pub struct Watch {
    pub id: String,
    pub name: String,
    pub countdown: bool,
    pub running: bool,
    /// Elapsed, or a countdown's time left ("−0:12" in overtime).
    pub time: String,
    /// A countdown that ran out.
    pub overtime: bool,
}

/// `watchViews`: the show's stopwatches in its order, with their time.
pub fn watches(view: &View, state: &RunState) -> Vec<Watch> {
    view.show
        .stopwatches
        .iter()
        .map(|watch| {
            let running = state.stopwatches.iter().find(|running| running.id == watch.id);
            let remaining = running.and_then(|running| running.remaining).or(watch.countdown);
            Watch {
                id: watch.id.clone(),
                name: watch.name.clone(),
                countdown: watch.countdown.is_some(),
                running: running.is_some_and(|running| running.running),
                time: match remaining {
                    Some(remaining) => countdown(remaining),
                    None => watch_time(running.map_or(0.0, |running| running.elapsed)),
                },
                overtime: remaining.is_some_and(|remaining| (remaining - 1e-6).ceil() < 0.0),
            }
        })
        .collect()
}

/// Starts, stops, restarts or resets a stopwatch (`api.stopwatch`), fire and forget.
pub fn act(store: &Store, id: &str, action: StopwatchAction) {
    store.post(Request::Stopwatch(id.to_owned(), action));
}

/// The name of a stopwatch added to those named `taken` (`add` of `StopwatchesDialog.svelte`): "Show", "Break",
/// "Act", the first not taken; else "Stopwatch n" after the count.
pub fn new_name(taken: &[&str]) -> String {
    let names = [t!("stopwatches.name_show"), t!("stopwatches.name_break"), t!("stopwatches.name_act")];
    names
        .into_iter()
        .find(|name| !taken.contains(&name.as_str()))
        .unwrap_or_else(|| t!("stopwatches.name_numbered", number = taken.len() + 1))
}

/// A countdown's start typed as `text` (`setCountdown`): the seconds if readable, more than 0 and at most
/// [`MAX_COUNTDOWN`]; `None` puts the old one back.
pub fn typed_countdown(text: &str) -> Option<f64> {
    crate::input::parse_clock(text).filter(|secs| *secs > 0.0 && *secs <= MAX_COUNTDOWN)
}

#[cfg(test)]
mod tests {
    use jq_show::{Show, Stopwatch};

    use super::*;
    use crate::model::WatchState;

    #[test]
    fn times_of_watches_and_countdowns() {
        let stopwatch =
            |id: &str, countdown: Option<f64>| Stopwatch { id: id.into(), name: id.into(), countdown };
        let show = Show {
            stopwatches: vec![
                stopwatch("up", None),
                stopwatch("down", Some(600.0)),
                stopwatch("over", Some(5.0)),
            ],
            ..Show::default()
        };
        let view = View { show, ..View::default() };
        let mut state = RunState::default();
        assert_eq!(
            watches(&view, &state).iter().map(|watch| watch.time.as_str()).collect::<Vec<_>>(),
            ["0:00", "10:00", "0:05"],
            "not started yet"
        );
        state.stopwatches = vec![
            WatchState { id: "up".into(), elapsed: 75.0, remaining: None, running: true },
            WatchState { id: "over".into(), elapsed: 17.0, remaining: Some(-12.0), running: true },
        ];
        let shown = watches(&view, &state);
        assert_eq!((shown[0].time.as_str(), shown[0].running, shown[0].countdown), ("1:15", true, false));
        assert_eq!((shown[1].time.as_str(), shown[1].running, shown[1].countdown), ("10:00", false, true));
        assert_eq!((shown[2].time.as_str(), shown[2].overtime), ("\u{2212}0:12", true));
        assert!(!shown[1].overtime);
    }

    #[test]
    fn new_watches_take_the_first_free_name() {
        let (show, brk, act) =
            (t!("stopwatches.name_show"), t!("stopwatches.name_break"), t!("stopwatches.name_act"));
        assert_eq!(new_name(&[]), show);
        assert_eq!(new_name(&[show.as_str()]), brk);
        assert_eq!(new_name(&[brk.as_str(), show.as_str()]), act);
        assert_eq!(
            new_name(&[show.as_str(), brk.as_str(), act.as_str()]),
            t!("stopwatches.name_numbered", number = 4)
        );
    }

    #[test]
    fn countdowns_as_typed() {
        assert_eq!(typed_countdown("2:30"), Some(150.0));
        assert_eq!(typed_countdown("0"), None);
        assert_eq!(typed_countdown("never"), None);
        assert_eq!(typed_countdown("100:00:01"), None, "longer than 100 h");
        assert_eq!(typed_countdown("100:00:00"), Some(MAX_COUNTDOWN));
    }
}
