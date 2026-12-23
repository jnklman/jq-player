//! The faders under the matrix (`matrix.rs`): one for each channel of the audio device, with what leaves it on a meter,
//! and one for the whole matrix ([`jq_core::OutputLevels`]). They are the mixer's ([`LevelStrip`]).
//!
//! Unlike the rest of the dialog they wait for no "Apply": a fader is heard while it is moved
//! ([`Request::SetOutputLevel`]) and stored where it is let go, and so it is if the end of a drag is not seen (the
//! window loses the keyboard, the dialog goes). What was sent is shown until the show thread has answered: views still
//! on their way would pull the fader back.
//!
//! The channels lie under the matrix's columns; the matrix scrolls them along.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, ScrollHandle, Subscription, TestSupportExt, Window, div, px,
    rgb,
};
use jq_backend::backend::Request;
use jq_core::{MeterOf, OutputLevel, OutputLevels, Route};
use jq_show::LevelLimits;

use super::crosspoints::Columns;
use super::matrix::{COLUMN, NAMES};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{FaderEvent, LevelStrip, StripLevel, StripLook, scroll_scope};

/// The height of a fader with its meter.
const FADER_HEIGHT: f32 = 150.0;
/// The bottom of a fader is silence, its top the most a level may be.
pub(super) const LIMITS: LevelLimits = LevelLimits { min_db: -60.0, max_db: Route::MAX_DB };

pub struct OutputFaders {
    store: Entity<Store>,
    pub(super) strips: HashMap<OutputLevel, LevelStrip>,
    /// As shown: what was set here last, else what the show thread says.
    levels: OutputLevels,
    /// What the show thread said when `levels` was last taken from it.
    seen: OutputLevels,
    /// Levels sent and not answered yet.
    waiting: usize,
    drag: Option<OutputLevel>,
    columns: Columns,
    /// The columns to draw.
    shown: Range<usize>,
    pub scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

fn stated(store: &Entity<Store>, cx: &App) -> OutputLevels {
    let show = store.read(cx).show.as_ref();
    show.map(|show| show.view.settings.output_levels.clone()).unwrap_or_default()
}

impl OutputFaders {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let levels = stated(&store, cx);
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| this.follow(cx)),
            // Nothing tells of the button any more.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    return;
                }
                let faders: Vec<_> = this.strips.values().map(|strip| strip.fader.clone()).collect();
                for fader in faders {
                    if fader.read(cx).is_dragged() {
                        fader.update(cx, |fader, cx| fader.abort(cx));
                    }
                }
            }),
            cx.on_release(|this, cx| {
                if let Some(of) = this.drag.take() {
                    let db = this.levels.get(of);
                    let store = this.store.read(cx);
                    store.send(|reply| Request::SetOutputLevel(of, db, Some(reply)), cx);
                }
            }),
        ];
        Self {
            store,
            strips: HashMap::new(),
            seen: levels.clone(),
            levels,
            waiting: 0,
            drag: None,
            columns: Columns::default(),
            shown: 0..0,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The columns of the matrix and which of them to draw.
    pub fn set_columns(&mut self, columns: &Columns, shown: Range<usize>) {
        if self.columns != *columns {
            self.columns = columns.clone();
        }
        self.shown = shown;
    }

    /// Takes the levels the show thread says, unless something of here is on its way there.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let stated = stated(&self.store, cx);
        if stated != self.seen && self.waiting == 0 && self.drag.is_none() {
            self.levels.clone_from(&stated);
            self.seen = stated;
            cx.notify();
        }
    }

    fn on_fader(&mut self, of: OutputLevel, event: FaderEvent, cx: &mut Context<Self>) {
        match event {
            FaderEvent::Dragged(db) => {
                self.drag = Some(of);
                self.levels.set(of, db);
                let _ = self.store.read(cx).backend().send(Request::SetOutputLevel(of, db, None));
                cx.notify();
            }
            FaderEvent::Dropped(db) | FaderEvent::Set(db) => self.set(of, db, cx),
            // It stays where it is heard.
            FaderEvent::Aborted => self.set(of, self.levels.get(of), cx),
        }
    }

    /// Sets a level for good.
    fn set(&mut self, of: OutputLevel, db: f64, cx: &mut Context<Self>) {
        self.drag = None;
        self.levels.set(of, db);
        self.waiting += 1;
        let answer = self.store.read(cx).request(|reply| Request::SetOutputLevel(of, db, Some(reply)), cx);
        cx.spawn(async move |this, cx| {
            let refused = !matches!(answer.await, Some(Ok(_)));
            let _ = this.update(cx, |this, cx| {
                this.waiting -= 1;
                if refused && this.waiting == 0 {
                    this.levels = stated(&this.store, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The controls of a level, as of now.
    fn strip(&mut self, of: OutputLevel, window: &mut Window, cx: &mut Context<Self>) -> &LevelStrip {
        let (look, meter, name) = match of {
            OutputLevel::Overall => (StripLook::Full, None, t!("routing.overall_level")),
            OutputLevel::Channel(channel) => (
                StripLook::Narrow,
                Some((MeterOf::Channel(channel), channel.to_string().into())),
                t!("routing.channel_level", channel = channel),
            ),
        };
        let shown = StripLevel { name: name.into(), limits: LIMITS, home: 0.0, level: self.levels.get(of) };
        let this = cx.weak_entity();
        let strip = self.strips.entry(of).or_insert_with(|| {
            let moved = move |this: &mut Self, event, cx: &mut Context<Self>| this.on_fader(of, event, cx);
            LevelStrip::new(look, &shown, meter, moved, window, cx)
        });
        let typed = move |db, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.set(of, db, cx));
        };
        strip.show(shown, typed, window, cx);
        strip
    }

    /// The fader of the whole matrix, under the names of the busses.
    fn overall(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let strip = self.strip(OutputLevel::Overall, window, cx);
        div()
            .id("matrix-overall")
            .flex()
            .flex_none()
            .w(px(NAMES))
            .justify_between()
            .p(space(2.0))
            .pl(space(3.0))
            .border_r_1()
            .border_color(rgb(color::LINE))
            .child(div().text(text::XS).text_color(rgb(color::MUTED_FOREGROUND)).child(t!("routing.overall")))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(space(21.0))
                    .items_center()
                    .gap(space(1.5))
                    .child(strip.controls(cx).h(px(FADER_HEIGHT)))
                    .child(div().w_full().child(strip.number.clone())),
            )
            .test_support()
    }

    /// The fader of the channel of column `at`.
    fn channel(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let channel = self.columns.channel(at);
        let strip = self.strip(OutputLevel::Channel(channel), window, cx);
        div()
            .id(ElementId::Name(format!("matrix-output-{channel}").into()))
            .absolute()
            .top_0()
            .left(px(at as f32 * COLUMN))
            .w(px(COLUMN))
            .py(space(2.0))
            .px(px(2.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(space(1.5))
            .child(strip.controls(cx).h(px(FADER_HEIGHT)))
            .child(div().w_full().child(strip.number.clone()))
            .test_support()
            .into_any_element()
    }
}

impl Render for OutputFaders {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.columns.count();
        let mut drawn: BTreeSet<usize> = self.shown.clone().filter(|at| *at < count).collect();
        drawn.extend((0..count).filter(|at| {
            let strip = self.strips.get(&OutputLevel::Channel(self.columns.channel(*at)));
            strip.is_some_and(|strip| strip.is_held(window, cx))
        }));
        let channels: Vec<_> = drawn.into_iter().map(|at| self.channel(at, window, cx)).collect();
        let content = div().relative().flex_none().h_full().w(px(count as f32 * COLUMN)).children(channels);
        let channels = div()
            .id("matrix-outputs")
            .size_full()
            .overflow_hidden()
            .track_scroll(&self.scroll)
            .child(content);
        div()
            .flex()
            .w_full()
            .border_t_1()
            .border_color(rgb(color::LINE_STRONG))
            .bg(rgb(color::PANEL_2))
            .child(self.overall(window, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(div().absolute().inset_0().child(scroll_scope(&self.scroll, channels))),
            )
    }
}
