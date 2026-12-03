//! The show's stopwatches and countdowns in the header (`Stopwatches.svelte`, `lib/stopwatches.ts`): name and time,
//! running ones bright with a green icon, a countdown in overtime red. They run in the backend. A click opens
//! start/stop, restart and reset in a popover, which stays open and follows the watch.

use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    Subscription, TestSupportExt, Window, div, px, rgb,
};
use jq_backend::backend::Request;
use jq_show::StopwatchAction;

use crate::assets::Icon;
use crate::format::{countdown, watch_time};
use crate::i18n::t;
use crate::model::{RunState, View};
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{PopoverExt, ghost, icon, outline, outline_content, pill, popover_panel};

/// `WatchView`: a stopwatch as the header shows it.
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

/// A stopwatch's button: `flex min-h-7 items-center gap-1.5 rounded-full border border-input bg-secondary px-2.5
/// text-xs hover:bg-accent`; a click opens its [`WatchPopover`].
pub fn watch_button(i: usize, watch: Watch, store: &Entity<Store>, cx: &App) -> impl IntoElement {
    let store = store.clone();
    let (id, name) = (watch.id.clone(), watch.name.clone());
    watch_pill(i, watch, cx).popover(Anchor::TopLeft, move |window, cx| {
        let (store, id, name) = (store.clone(), id.clone(), name.clone());
        cx.new(|cx| WatchPopover::new(store, id, name, window, cx))
    })
}

fn watch_pill(i: usize, watch: Watch, cx: &App) -> Button {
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

/// The popover of a stopwatch (`Popover.Content` of `Stopwatches.svelte`: `w-auto gap-1.5 p-2`, the buttons one
/// below the other): Start or Stop, Restart, Reset. Each is fire and forget; the popover stays open.
pub struct WatchPopover {
    store: Entity<Store>,
    id: String,
    name: String,
    focus: FocusHandle,
    _observe: Subscription,
}

impl WatchPopover {
    fn new(store: Entity<Store>, id: String, name: String, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, id, name, focus: cx.focus_handle(), _observe: observe }
    }

    fn running(&self, cx: &App) -> bool {
        self.store.read(cx).state.stopwatches.iter().any(|watch| watch.id == self.id && watch.running)
    }

    fn act(&self, action: StopwatchAction, cx: &App) {
        self.store.read(cx).post(Request::Stopwatch(self.id.clone(), action));
    }
}

impl EventEmitter<DismissEvent> for WatchPopover {}

impl Focusable for WatchPopover {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WatchPopover {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.running(cx);
        let (action, glyph, label) = if running {
            (StopwatchAction::Stop, Icon::PauseFill, t!("stopwatch_action.stop"))
        } else {
            (StopwatchAction::Start, Icon::PlayFill, t!("stopwatch_action.start"))
        };
        let label_ = t!("stopwatches.watch_named", name = self.name.as_str());
        popover_panel("watch-popover", label_, &self.focus, cx)
            .w_auto()
            .gap(space(1.5))
            .p(space(2.0))
            .child(
                outline("watch-start", true, cx)
                    .accessibility_label(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.act(action, cx)))
                    .child(outline_content().child(icon(glyph, px(14.0))).child(label)),
            )
            .child(
                outline("watch-restart", true, cx)
                    .accessibility_label(t!("stopwatches.restart"))
                    .on_click(cx.listener(|this, _, _, cx| this.act(StopwatchAction::Restart, cx)))
                    .child(outline_content().child(t!("stopwatches.restart"))),
            )
            .child(
                ghost("watch-reset", true, cx)
                    .accessibility_label(t!("common.reset"))
                    .min_h(space(8.0))
                    .px(space(3.0))
                    .on_click(cx.listener(|this, _, _, cx| this.act(StopwatchAction::Reset, cx)))
                    .child(
                        outline_content()
                            .child(icon(Icon::ArrowCounterClockwise, px(14.0)))
                            .child(t!("common.reset")),
                    ),
            )
            .test_support()
    }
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
