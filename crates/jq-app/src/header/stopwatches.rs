//! The show's stopwatches and countdowns in the header (times from [`crate::stopwatches`]): name and time, running ones
//! bright with a green icon, a countdown in overtime red. They run in the backend. A click opens start/stop, restart
//! and reset in a popover, which stays open and follows the watch.

use crate::widgets::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, App, Context, DismissEvent, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Render,
    Subscription, TestSupportExt, Window, div, px, rgb,
};

use crate::assets::Icon;
use crate::i18n::t;
use crate::stopwatches::{Watch, watch_buttons};
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{PopoverExt, icon, pill, popover_panel};

/// A stopwatch's button, a pill with its icon, name and time; a click opens its [`WatchPopover`].
pub fn watch_button(i: usize, watch: Watch, store: &Entity<Store>) -> impl IntoElement {
    let store = store.clone();
    let (id, name) = (watch.id.clone(), watch.name.clone());
    watch_pill(i, watch).popover(Anchor::TopLeft, move |_, cx| {
        let (store, id, name) = (store.clone(), id.clone(), name.clone());
        cx.new(|cx| WatchPopover::new(store, id, name, cx))
    })
}

fn watch_pill(i: usize, watch: Watch) -> Button {
    let foreground = if watch.running { color::FG } else { color::MUTED_FOREGROUND };
    let label = if watch.countdown {
        t!("stopwatches.countdown_named", name = watch.name.as_str())
    } else {
        t!("stopwatches.watch_named", name = watch.name.as_str())
    };
    pill(("watch", i), foreground).accessibility_label(label).child(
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

/// The popover of a stopwatch, the buttons one below the other: Start or Stop, Restart, Reset. Each is fire and forget;
/// the popover stays open.
pub struct WatchPopover {
    store: Entity<Store>,
    id: String,
    name: String,
    focus: FocusHandle,
    _observe: Subscription,
}

impl WatchPopover {
    fn new(store: Entity<Store>, id: String, name: String, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&store, |_, _, cx| cx.notify());
        Self { store, id, name, focus: cx.focus_handle(), _observe: observe }
    }

    fn running(&self, cx: &App) -> bool {
        self.store.read(cx).state.stopwatches.iter().any(|watch| watch.id == self.id && watch.running)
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
        let label = t!("stopwatches.watch_named", name = self.name.as_str());
        popover_panel("watch-popover", label, &self.focus, cx)
            .w_auto()
            .gap(space(1.5))
            .p(space(2.0))
            .children(watch_buttons(
                0,
                &self.id,
                self.running(cx),
                self.store.read(cx).operated(),
                &self.store,
            ))
            .test_support()
    }
}
