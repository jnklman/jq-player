//! The show's stopwatches and countdowns in the header (`Stopwatches.svelte`, `lib/stopwatches.ts`): name and time,
//! running ones bright with a green icon, a countdown in overtime red. They run in the backend. A click opens
//! start/stop and reset in a popover, a later step.

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{App, FontWeight, div, px, rgb};

use crate::assets::Icon;
use crate::format::{countdown, watch_time};
use crate::i18n::t;
use crate::model::{RunState, View};
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{icon, pill};

/// `WatchView`: a stopwatch as the header shows it.
#[derive(Debug, PartialEq)]
pub struct Watch {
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

/// A stopwatch's button: `flex min-h-7 items-center gap-1.5 rounded-full border border-input bg-secondary px-2.5
/// text-xs hover:bg-accent`.
pub fn watch_button(i: usize, watch: Watch, cx: &App) -> Button {
    let foreground = if watch.running { color::FG } else { color::MUTED_FOREGROUND };
    let label = if watch.countdown {
        t!("stopwatches.countdown_named", name = watch.name.as_str())
    } else {
        t!("stopwatches.watch_named", name = watch.name.as_str())
    };
    pill(("watch", i), foreground, cx).accessibility_label(label).child(
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .px(space(2.5))
            .text(text::XS)
            .child(
                icon(if watch.countdown { Icon::ClockCountdown } else { Icon::Timer }, px(14.0))
                    .text_color(rgb(if watch.running { color::GO } else { foreground })),
            )
            .child(div().max_w(px(112.0)).truncate().child(watch.name))
            .child(
                div()
                    .mono()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(watch.overtime, |this| this.text_color(rgb(color::STOP_SOFT)))
                    .child(watch.time),
            ),
    )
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
}
