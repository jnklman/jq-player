//! The mixer: a strip for each bus of the show, in its order, with a fader, the level as a number, a meter, a mute
//! button and, once the bus was moved away from it, the way back to the saved level. The strips are all one width and
//! scroll sideways; a high panel stacks the parts of a strip, a low one puts them beside the fader ([`LOW`]). Only the
//! strips in view (and a few around them) are drawn, so 64 busses cost no more than a few.
//!
//! - Edit mode: moving a fader changes the show. While it is dragged the bus is only moved live
//!   ([`Control::BusLevel`]), so it is heard at once and no show is copied for it; where it is let go becomes the saved
//!   level, one edit and one undo step. Quick steps of the keys are one step too.
//! - Show mode: a fader moves the bus live and nothing is saved.
//! - A mute is live in both modes.
//!
//! A drag whose end is not seen (the window loses the keyboard, the mode changes, the panel goes, the button came up
//! unnoticed) must not leave a level behind that was only tried: in edit mode the bus goes back to where it was; in show
//! mode it stays where it is heard. A level sent is shown until the state says it, or a moment has passed ([`SETTLE`]):
//! states still on their way would pull the fader back.
//!
//! The meters are views of their own ([`meter`]), fed past the store ([`meters`]).

mod meter;
mod meters;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, Pixels, Role, ScrollHandle, SharedString, Size, Subscription,
    TestSupportExt, Window, div, px, rgb,
};
use jq_backend::session::EditOp;
use jq_core::Control;
use jq_show::{Bus, SILENCE_DB};

use super::PanelId;
use super::frame::PanelFrame;
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::format::db;
use crate::i18n::t;
use crate::layout::Placement;
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    FADER_WIDTH, Fader, FaderEvent, HoverBar, HoverBarExt, NumberField, NumberSpec, Tip, TipExt, filled,
    icon, measured_size, new_step_run, outline, outline_icon, scroll_scope, set_step_run,
};
use meter::MeterView;
pub use meters::shared_meters;

/// The width of a strip whose parts are stacked, and of one that has them beside the fader.
const STACKED: f32 = 100.0;
const BESIDE: f32 = 180.0;
/// The least height (px) of the strips that stacks their parts.
const LOW: f32 = 250.0;
/// The strips drawn beyond those in view on either side: Tab goes on to them.
const SPARE: usize = 2;
/// How long a level that was sent is shown although the state does not say it.
const SETTLE: Duration = Duration::from_millis(500);
/// The longest pause between two steps of the keys that are one undo step.
const RUN_GAP: Duration = Duration::from_secs(1);

/// The controls of a bus, kept while the show has it.
struct Strip {
    fader: Entity<Fader>,
    number: Entity<NumberField>,
    meter: Entity<MeterView>,
    _moved: Subscription,
}

/// A fader being dragged.
struct Drag {
    bus: String,
    level: f64,
    /// The level it had, and the one saved then.
    before: f64,
    saved: f64,
    /// It is to change the show.
    editing: bool,
    /// The show and where the panel was then.
    show: PathBuf,
    placement: Placement,
}

pub struct Mixer {
    store: Entity<Store>,
    strips: HashMap<String, Strip>,
    drag: Option<Drag>,
    /// The levels sent that the state does not say yet, each until when.
    sent: HashMap<String, (f64, Instant)>,
    /// The run of quick steps under way: its bus, its id, when the last one was.
    run: Option<(String, u64, Instant)>,
    /// Counts the shows opened, for answers that come after the next one.
    shows: Rc<Cell<u64>>,
    scroll: ScrollHandle,
    bar: HoverBar,
    size: Option<Size<Pixels>>,
    _subscriptions: Vec<Subscription>,
}

/// The strips to draw of `count`, `width` px each, of a panel that shows `view` px from `scrolled` on.
fn in_view(scrolled: f32, view: f32, width: f32, count: usize) -> std::ops::Range<usize> {
    let first = (scrolled.max(0.0) / width) as usize;
    let last = first + (view / width).ceil() as usize + 1 + SPARE;
    first.saturating_sub(SPARE).min(count)..last.min(count)
}

impl Mixer {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&store, |this, _, cx| {
                this.follow(cx);
                cx.notify();
            }),
            cx.subscribe(&store, |this, _, event: &StoreEvent, _| {
                if *event == StoreEvent::ShowReplaced {
                    // The levels tried went with the old show; the new one may have a bus of the same id.
                    this.drag = None;
                    this.sent.clear();
                    this.strips.clear();
                    this.shows.set(this.shows.get() + 1);
                }
            }),
            // Nothing tells of the button any more.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.abort(cx);
                }
            }),
            cx.on_release(|this, cx| {
                if let Some(drag) = this.drag.take() {
                    let store = this.store.read(cx);
                    if let Some(back) = drag.back(store) {
                        store.control(live(&drag.bus, back));
                    }
                }
            }),
        ];
        Self {
            store,
            strips: HashMap::new(),
            drag: None,
            sent: HashMap::new(),
            run: None,
            shows: Rc::default(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            size: None,
            _subscriptions: subscriptions,
        }
    }

    /// The level of `bus` to show: where it is dragged to, what was sent last, what the state says.
    fn level(&self, bus: &Bus, cx: &gpui_kit::App) -> f64 {
        if let Some(drag) = self.drag.as_ref().filter(|drag| drag.bus == bus.id) {
            return drag.level;
        }
        self.sent.get(&bus.id).map_or_else(|| stated(self.store.read(cx), bus), |(level, _)| *level)
    }

    /// The store changed: ends a drag that no longer stands on what it began on, and forgets the levels the state says.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if let Some(drag) = &self.drag
            && !drag.stands(store)
        {
            self.abort(cx);
        }
        let now = cx.background_executor().now();
        let store = self.store.read(cx);
        self.sent.retain(|id, (level, until)| {
            let bus = bus_of(store, id);
            now < *until && bus.is_some_and(|bus| (stated(store, bus) - *level).abs() > 0.05)
        });
        let busses = store.show.as_ref().map(|show| show.view.show.busses.as_slice()).unwrap_or_default();
        self.strips.retain(|id, _| busses.iter().any(|bus| bus.id == *id));
    }

    /// Ends a drag whose end will not be seen (see the module documentation).
    fn abort(&mut self, cx: &mut Context<Self>) {
        let faders: Vec<_> = self.strips.values().map(|strip| strip.fader.clone()).collect();
        // Also one that was pressed and has not moved.
        for fader in faders {
            if fader.read(cx).is_dragged() {
                fader.update(cx, |fader, cx| fader.abort(cx));
            }
        }
        let Some(drag) = self.drag.take() else { return };
        let store = self.store.read(cx);
        match drag.back(store) {
            Some(back) => {
                store.control(live(&drag.bus, back));
                self.expect(&drag.bus, back, cx);
            }
            None if !drag.editing => self.expect(&drag.bus, drag.level, cx),
            None => {}
        }
        cx.notify();
    }

    /// Shows `level` for `bus` until the state says it, but not for ever.
    fn expect(&mut self, bus: &str, level: f64, cx: &mut Context<Self>) {
        let until = cx.background_executor().now() + SETTLE;
        self.sent.insert(bus.to_owned(), (level, until));
        let timer = cx.background_executor().timer(SETTLE);
        cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                let now = cx.background_executor().now();
                let before = this.sent.len();
                this.sent.retain(|_, (_, until)| now < *until);
                if this.sent.len() != before {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Sets the level of `bus`: saved in edit mode, else live. `tried`: the level the bus goes back to if the edit is
    /// refused, where it was moved live already.
    fn set(&mut self, bus: &str, level: f64, tried: Option<f64>, cx: &mut Context<Self>) {
        self.expect(bus, level, cx);
        if !self.store.read(cx).editing() {
            self.store.read(cx).control(live(bus, level));
            return;
        }
        let op = EditOp::SetBusLevel { bus: bus.to_owned(), level_db: level };
        let (this, shows, show) = (cx.weak_entity(), self.shows.clone(), self.shows.get());
        let bus = bus.to_owned();
        let refused = move |store: &mut Store, cx: &mut Context<Store>| {
            if shows.get() != show {
                return;
            }
            if let Some(before) = tried {
                store.control(live(&bus, before));
            }
            let _ = this.update(cx, |this, cx| {
                this.sent.remove(&bus);
                cx.notify();
            });
        };
        self.store.update(cx, |store, cx| store.edit_or(op, |_, _| {}, refused, cx));
    }

    fn on_fader(&mut self, id: &str, event: FaderEvent, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(show) = &store.show else { return };
        let Some(bus) = bus_of(store, id) else { return };
        match event {
            FaderEvent::Dragged(level) => {
                if self.drag.as_ref().is_none_or(|drag| drag.bus != id) {
                    let drag = Drag {
                        bus: id.to_owned(),
                        level,
                        before: self.level(bus, cx),
                        saved: bus.level_db,
                        editing: store.editing(),
                        show: show.view.path.clone(),
                        placement: store.layout.placement(PanelId::Mixer),
                    };
                    self.drag = Some(drag);
                }
                store.control(live(id, level));
                if let Some(drag) = &mut self.drag {
                    drag.level = level;
                }
                cx.notify();
            }
            FaderEvent::Dropped(level) => {
                let Some(drag) = self.drag.take() else { return };
                if drag.editing && store.editing() {
                    self.set(id, level, Some(drag.before), cx);
                } else {
                    // It is there already.
                    self.expect(id, level, cx);
                }
            }
            FaderEvent::Aborted => self.abort(cx),
            FaderEvent::Set(level) => {
                let now = cx.background_executor().now();
                let going = self
                    .run
                    .take()
                    .filter(|(of, _, last)| of == id && now.saturating_duration_since(*last) < RUN_GAP);
                let run = going.map_or_else(|| new_step_run(cx), |(_, run, _)| run);
                self.run = Some((id.to_owned(), run, now));
                let outer = set_step_run(Some(run), cx);
                self.set(id, level, None, cx);
                set_step_run(outer, cx);
            }
        }
    }

    /// The controls of `bus`, as of now.
    fn strip(&mut self, bus: &Bus, window: &mut Window, cx: &mut Context<Self>) -> &Strip {
        let limits = self
            .store
            .read(cx)
            .show
            .as_ref()
            .map(|show| show.view.show.level_limits.of_busses())
            .unwrap_or_default();
        let level = self.level(bus, cx);
        let name: SharedString = bus.name.clone().into();
        let label: SharedString = t!("mixer.fader", bus = &bus.name).into();
        let spec = NumberSpec {
            min: Some(SILENCE_DB),
            max: Some(limits.max_db),
            step: 0.5,
            integer: false,
            optional: false,
        };
        let id = bus.id.clone();
        let this = cx.weak_entity();
        let strip = self.strips.entry(bus.id.clone()).or_insert_with(|| {
            let fader = cx.new(|cx| Fader::new(label.clone(), limits, cx));
            let of = id.clone();
            let moved =
                cx.subscribe(&fader, move |this, _, event: &FaderEvent, cx| this.on_fader(&of, *event, cx));
            let number = cx.new(|cx| {
                let mut field = NumberField::new(label.clone(), spec, window, cx);
                field.set_height(space(7.0));
                field
            });
            let meter = cx.new(|cx| MeterView::new(id.clone(), name.clone(), cx));
            Strip { fader, number, meter, _moved: moved }
        });
        strip.fader.update(cx, |fader, cx| fader.show(label.clone(), limits, level, window, cx));
        strip.meter.update(cx, |meter, _| meter.set_name(&name));
        let silent = level <= SILENCE_DB;
        strip.number.update(cx, |field, cx| {
            field.set_name(label, cx);
            // Silence is no number: the empty field says it, and a step starts at the bottom of the fader.
            field.configure(spec, Some("dB".into()), "\u{2212}∞".into(), window, cx);
            field.step_from(Some(limits.min_db));
            field.on_change(move |level, _, cx| {
                let Some(level) = level else { return };
                let level = if level <= limits.min_db { SILENCE_DB } else { level };
                let _ = this.update(cx, |this, cx| this.set(&id, level, None, cx));
            });
            field.show((!silent).then_some(level), false, window, cx);
        });
        strip
    }

    fn mute_button(&self, bus: &Bus, muted: bool) -> impl IntoElement + use<> {
        let label =
            if muted { t!("mixer.unmute", bus = &bus.name) } else { t!("mixer.mute", bus = &bus.name) };
        let glyph = if muted { Icon::SpeakerSlash } else { Icon::SpeakerHigh };
        let button = if muted { filled("mute", color::STOP_BG, color::FG) } else { outline("mute", true) };
        let (store, id) = (self.store.clone(), bus.id.clone());
        div().flex_1().flex().min_w_0().child(
            button
                .w_full()
                .h(space(7.0))
                .p_0()
                .rounded(radius::MD)
                .toggled(muted)
                .accessibility_label(t!("mixer.mute", bus = &bus.name))
                .with_tip(Tip::new(label))
                .on_click(move |_, _, cx| {
                    let muted = Some(!muted);
                    store.read(cx).control(Control::BusMute { bus: id.clone(), muted });
                })
                .child(icon(glyph, px(16.8))),
        )
    }

    /// The way back to the saved level; its place is kept while there is none.
    fn reset_button(&self, bus: &Bus, shown: bool, cx: &mut Context<Self>) -> AnyElement {
        if !shown {
            return div().flex_none().size(space(7.0)).into_any_element();
        }
        let (id, saved) = (bus.id.clone(), bus.level_db);
        let level = db(Some(saved));
        outline("reset", true)
            .flex_none()
            .size(space(7.0))
            .p_0()
            .rounded(radius::MD)
            .accessibility_label(t!("mixer.reset_name", bus = &bus.name, level = &level))
            .with_tip(Tip::new(t!("mixer.reset", level = &level)))
            .on_click(cx.listener(move |this, _, _, cx| {
                // Only the level: a muted bus must not be heard for it.
                this.store.read(cx).control(live(&id, saved));
                this.expect(&id, saved, cx);
            }))
            .child(icon(Icon::ArrowCounterClockwise, px(16.8)))
            .into_any_element()
    }

    /// The strip of `bus`, the `at`th, `width` wide.
    fn draw(
        &mut self,
        bus: &Bus,
        at: usize,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.store.read(cx).state.busses.iter().find(|state| state.id == bus.id);
        let (muted, differs) = state.map_or((false, false), |state| (state.muted, state.differs));
        // While a level is on its way into the show it only differs for a moment.
        let on_its_way = self.store.read(cx).editing()
            && (self.sent.contains_key(&bus.id) || self.drag.as_ref().is_some_and(|drag| drag.bus == bus.id));
        let buttons = div()
            .flex()
            .flex_none()
            .w_full()
            .gap(space(1.0))
            .child(self.mute_button(bus, muted))
            .child(self.reset_button(bus, differs && !on_its_way, cx));
        let name = div()
            .id("name")
            .flex_none()
            .w_full()
            .truncate()
            .text_center()
            .text(text::XS)
            .font_weight(FontWeight::SEMIBOLD)
            .child(bus.name.clone())
            .with_tip(Tip::new(bus.name.clone()));
        let strip = self.strip(bus, window, cx);
        let number = div().flex_none().w_full().child(strip.number.clone());
        let controls = div()
            .flex()
            .flex_none()
            .w(px(FADER_WIDTH + space(1.5).as_f32() + meter::WIDTH))
            .gap(space(1.5))
            // Muted, the fader still says where the bus would be heard.
            .child(strip.fader.clone())
            .child(strip.meter.clone());
        let frame = div()
            .id(("bus-strip", at))
            .role(Role::Group)
            .aria_label(SharedString::from(t!("mixer.name", bus = &bus.name)))
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(at as f32 * width))
            .w(px(width))
            .p(space(2.0))
            .border_r_1()
            .border_color(rgb(color::LINE))
            .flex()
            .gap(space(2.0));
        let frame = if width == STACKED {
            frame
                .flex_col()
                .items_center()
                .child(name)
                .child(controls.flex_1().min_h_0())
                .child(number)
                .child(buttons)
        } else {
            let beside = div().flex().flex_1().min_w_0().flex_col().gap(space(2.0));
            frame.child(beside.child(name).child(number).child(buttons)).child(controls.h_full())
        };
        frame.test_support().into_any_element()
    }

    /// All back to the saved levels, the busses, their channels.
    fn actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let moved = self.store.read(cx).state.busses.iter().any(|bus| bus.differs || bus.muted);
        let open = |id: &'static str, glyph: Icon, name: String, tip: String, kind: DialogKind| {
            let store = self.store.clone();
            outline_icon(id, glyph, true)
                .accessibility_label(name)
                .with_tip(Tip::new(tip))
                .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(kind, cx)))
        };
        let reset = outline_icon("mixer-reset", Icon::ArrowCounterClockwise, moved)
            .accessibility_label(t!("mixer.reset_all"))
            .with_tip(Tip::new(t!("mixer.reset_all_tip")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.sent.clear();
                this.store.read(cx).control(Control::BusReset { bus: None });
                cx.notify();
            }));
        let busses = t!("busses.title");
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(reset)
            .child(open("mixer-busses", Icon::PencilSimple, busses.clone(), busses, DialogKind::Busses))
            .child(open(
                "mixer-routing",
                Icon::SpeakerHifi,
                t!("busses.routing"),
                t!("busses.routing_tip"),
                DialogKind::Settings(Some(SettingsTab::Routing)),
            ))
    }
}

impl Drag {
    /// Whether what it began on is still so.
    fn stands(&self, store: &Store) -> bool {
        self.same_show(store)
            && store.editing() == self.editing
            && bus_of(store, &self.bus).is_some()
            && store.layout.placement(PanelId::Mixer) == self.placement
    }

    fn same_show(&self, store: &Store) -> bool {
        store.show.as_ref().is_some_and(|show| show.view.path == self.show)
    }

    /// The level the bus goes back to if the drag ends without being let go; `None`: it stays, or there is none.
    fn back(&self, store: &Store) -> Option<f64> {
        let bus = bus_of(store, &self.bus).filter(|_| self.editing && self.same_show(store))?;
        // At the saved level it goes to the one saved now (undone meanwhile).
        Some(if self.before == self.saved { bus.level_db } else { self.before })
    }
}

fn bus_of<'a>(store: &'a Store, id: &str) -> Option<&'a Bus> {
    store.show.as_ref()?.view.show.busses.iter().find(|bus| bus.id == id)
}

/// Where the state says `bus` is; before the first one, where it is saved.
fn stated(store: &Store, bus: &Bus) -> f64 {
    store.state.busses.iter().find(|state| state.id == bus.id).map_or(bus.level_db, |state| state.level_db)
}

/// Moves `bus` to `level`, at once and live only.
fn live(bus: &str, level: f64) -> Control {
    Control::BusLevel { bus: bus.to_owned(), db: level, fade: 0.0, relative: false }
}

impl Render for Mixer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PanelFrame::new(PanelId::Mixer.title()).panel(PanelId::Mixer);
        let busses = self.store.read(cx).show.as_ref().map(|show| show.view.show.busses.clone());
        let Some(busses) = busses else {
            return frame.child(
                div()
                    .id("mixer-none")
                    .p(space(4.0))
                    .text(text::arbitrary(13.0))
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("mixer.none"))
                    .test_support(),
            );
        };
        let size = self.size.unwrap_or_default();
        let width = if f32::from(size.height) < LOW { BESIDE } else { STACKED };
        let mut drawn: BTreeSet<usize> =
            in_view(-f32::from(self.scroll.offset().x), f32::from(size.width), width, busses.len()).collect();
        // What has the focus or is dragged stays drawn wherever the strips are scrolled, or it would lose it.
        drawn.extend(busses.iter().enumerate().filter_map(|(at, bus)| {
            let strip = self.strips.get(&bus.id)?;
            let fader = strip.fader.read(cx);
            let kept = fader.is_dragged()
                || fader.focus.is_focused(window)
                || strip.number.read(cx).has_focus(window, cx);
            kept.then_some(at)
        }));
        let strips: Vec<_> = if self.size.is_some() {
            drawn.into_iter().map(|at| self.draw(&busses[at], at, width, window, cx)).collect()
        } else {
            // The first frame only measures.
            Vec::new()
        };
        let content =
            div().relative().flex_none().h_full().w(px(busses.len() as f32 * width)).children(strips);
        // A wheel scrolls them sideways: there is nothing above or below.
        let scroller = div()
            .id("mixer-scroll")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .child(content);
        let area = div()
            .id("mixer-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(measured_size(|this: &mut Self| &mut this.size, cx))
            .child(scroll_scope(&self.scroll, scroller))
            .children(self.bar.sideways_scrollbar(&self.scroll, Instant::now()))
            .hover_bar(|this: &mut Self| &mut this.bar, cx);
        frame.actions(self.actions(cx)).child(area)
    }
}
