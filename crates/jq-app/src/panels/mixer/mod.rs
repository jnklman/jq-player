//! The mixer: a strip for each bus of the show, in its order, with a fader, the level as a number, a meter and a
//! mute button, and under them its effects ([`effects::EffectList`]), which fold away for all busses at once. The strips
//! scroll sideways; a high panel stacks the parts of a strip, a low one puts them beside the fader ([`Plan`]). The list
//! opens right by the row that folds it. Where that makes the strips wider, the one that was clicked stays under the
//! pointer ([`Mixer::keep_in_place`]). Only the strips in view (and a few around them) are drawn, so 64 busses cost no
//! more than a few.
//!
//! - Edit mode: moving a fader changes the show. While it is dragged the bus is only moved live
//!   ([`Control::BusLevel`]), so it is heard at once and no show is copied for it; where it is let go becomes the saved
//!   level, one edit and one undo step. Quick steps of the keys are one step too. A double click goes to 0 dB.
//! - Show mode: a fader moves the bus live and nothing is saved. A double click goes back to the saved level.
//! - A mute is live in both modes.
//! - An effect is switched in the show in edit mode and live in show mode, as a level is. What was switched live stays
//!   so when the mode changes, marked as not saved; the next switch in edit mode takes its place.
//! - "FX" opens the bus with its effects in the inspector ([`Store::inspect_bus`]).
//!
//! A drag whose end is not seen (the window loses the keyboard, the mode changes, the panel goes, the button came up
//! unnoticed) must not leave a level behind that was only tried: in edit mode the bus goes back to where it was; in show
//! mode it stays where it is heard. A level sent is shown until the state says it, or a moment has passed ([`SETTLE`]):
//! states still on their way would pull the fader back.
//!
//! The controls of a strip are a [`LevelStrip`]; its meter is a view of its own, fed past the store ([`crate::meters`]).

mod effects;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Entity, FontWeight, Pixels, Role, ScrollHandle, SharedString, Size,
    Subscription, TestSupportExt, Window, div, point, px, rgb,
};
use jq_backend::session::EditOp;
use jq_core::{BusState, Control, MeterOf};
use jq_show::Bus;

use super::PanelId;
use super::frame::{PanelFrame, empty_note};
use crate::assets::Icon;
use crate::dialogs::DialogKind;
use crate::dialogs::settings::SettingsTab;
use crate::i18n::t;
use crate::layout::{Layout, Placement};
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{
    FaderEvent, HoverBar, HoverBarExt, LevelStrip, RUN_GAP, StripLevel, StripLook, Tip, TipExt, filled,
    fold_row, icon, in_step_run, measured_size, new_step_run, outline, outline_icon, scroll_scope,
};
use effects::{EffectList, listed};

/// The width of a strip whose parts are stacked, and of one that has them beside the fader.
const STACKED: f32 = 118.0;
const BESIDE: f32 = 192.0;
/// The least height (px) of the strips that stacks their parts, without effects.
const LOW: f32 = 250.0;
/// How high (px) a strip is with the name, the level, the buttons and the row that folds the effects beside the fader.
const COLUMN: f32 = 132.0;
/// The effects that must be seen at once for their list to go under that row; else it goes beside it.
const UNDER: usize = 4;
/// The room between the parts of a strip, and around them.
const GAP: f32 = 8.0;
/// The strips drawn beyond those in view on either side: Tab goes on to them.
const SPARE: usize = 2;
/// How long a level that was sent is shown although the state does not say it.
const SETTLE: Duration = Duration::from_millis(500);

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
    /// The controls of the busses, kept while the show has them.
    strips: HashMap<String, LevelStrip>,
    /// The lists of their effects, likewise.
    lists: HashMap<String, Entity<EffectList>>,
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
    folded: Option<Folded>,
    slack: Slack,
    _subscriptions: Vec<Subscription>,
}

/// The strips to draw, whose left edges are `edges` (and the right one of the last), of a panel that shows `view` px
/// from `scrolled` on.
fn in_view(scrolled: f32, view: f32, edges: &[f32]) -> std::ops::Range<usize> {
    let count = edges.len().saturating_sub(1);
    let first = edges.partition_point(|edge| *edge <= scrolled).saturating_sub(1 + SPARE);
    let last = edges.partition_point(|edge| *edge < scrolled + view) + SPARE;
    first.min(count)..last.min(count)
}

/// The row that folds the lists was clicked in the strip of `bus`, whose left edge was at `left` in the panel.
struct Folded {
    bus: String,
    left: f32,
    by_pointer: bool,
}

/// Room beyond the strips that lets one of them stay where it is although there is nothing to scroll: before the first
/// one, and the least width of them all with it. Only until the pointer leaves them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Slack {
    lead: f32,
    width: f32,
}

impl Slack {
    /// How far to scroll, and with how much slack, so that a strip whose left edge is `edge` from the first one's is at
    /// `left` in a panel that shows `view` px.
    fn keeping(edge: f32, left: f32, view: f32) -> (f32, Self) {
        let scrolled = (edge - left).max(0.0);
        (scrolled, Self { lead: (left - edge).max(0.0), width: scrolled + view })
    }
}

/// Where the parts of a strip are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// One above the other, the effects at the bottom.
    Stacked,
    /// In a column beside the fader, the effects at its foot.
    Under,
    /// In a column beside the fader, the effects between the two.
    Beside,
}

/// How the strips are laid out: all of them alike, so that their parts line up.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    shape: Shape,
    /// The effects are listed.
    open: bool,
    /// Stacked: how high the lists of effects are with the row that folds them; 0 without any effects.
    effects: f32,
}

impl Plan {
    /// For strips `height` px high; `most`: the effects of the bus that has the most. Whether the lists are open does
    /// not change the shape, or the row that folds them would jump elsewhere.
    fn of(height: f32, most: usize, open: bool) -> Self {
        let fold = if most > 0 { GAP + effects::FOLD } else { 0.0 };
        let rows = |count: usize| count as f32 * effects::ROW;
        // At least two rows of a list are to be seen, and the fader keeps the height it has in the lowest strips.
        let shape = if height >= LOW + fold + rows(most.min(2)) {
            Shape::Stacked
        } else if height >= COLUMN + rows(most.min(UNDER)) {
            Shape::Under
        } else {
            Shape::Beside
        };
        let effects = if shape == Shape::Stacked {
            let list = if open { rows(most) } else { 0.0 };
            (fold - GAP).max(0.0) + list.min(height - LOW - fold)
        } else {
            0.0
        };
        Self { shape, open, effects }
    }

    /// The width of a strip.
    fn width(&self, has_effects: bool) -> f32 {
        match self.shape {
            Shape::Stacked => STACKED,
            Shape::Beside if self.open && has_effects => BESIDE + GAP + effects::BESIDE,
            Shape::Under | Shape::Beside => BESIDE,
        }
    }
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
                    this.lists.clear();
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
            lists: HashMap::new(),
            drag: None,
            sent: HashMap::new(),
            run: None,
            shows: Rc::default(),
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            size: None,
            folded: None,
            slack: Slack::default(),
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
        let has_effects = |bus: &Bus| !listed(bus, state_of(store, &bus.id)).is_empty();
        self.lists.retain(|id, _| busses.iter().any(|bus| bus.id == *id && has_effects(bus)));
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
                    .filter(|(of, _, last)| of == id && now.saturating_duration_since(*last) <= RUN_GAP);
                let run = going.map_or_else(|| new_step_run(cx), |(_, run, _)| run);
                self.run = Some((id.to_owned(), run, now));
                in_step_run(Some(run), cx, |cx| self.set(id, level, None, cx));
            }
        }
    }

    /// The controls of `bus`, as of now.
    fn strip(&mut self, bus: &Bus, window: &mut Window, cx: &mut Context<Self>) -> &LevelStrip {
        let limits = self
            .store
            .read(cx)
            .show
            .as_ref()
            .map(|show| show.view.show.level_limits.of_busses())
            .unwrap_or_default();
        let level = self.level(bus, cx);
        let home = if self.store.read(cx).editing() { 0.0 } else { bus.level_db };
        let disabled = !self.store.read(cx).operated();
        let name: SharedString = bus.name.clone().into();
        let shown =
            StripLevel { name: t!("mixer.fader", bus = &bus.name).into(), limits, home, level, disabled };
        let id = bus.id.clone();
        let this = cx.weak_entity();
        let strip = self.strips.entry(bus.id.clone()).or_insert_with(|| {
            let (of, meter) = (id.clone(), (MeterOf::Bus(id.clone()), name.clone()));
            let moved = move |this: &mut Self, event, cx: &mut Context<Self>| this.on_fader(&of, event, cx);
            LevelStrip::new(StripLook::Full, &shown, Some(meter), moved, window, cx)
        });
        if let Some(meter) = &strip.meter {
            meter.update(cx, |meter, _| meter.set_name(&name));
        }
        let typed = move |level, cx: &mut gpui_kit::App| {
            let _ = this.update(cx, |this, cx| this.set(&id, level, None, cx));
        };
        strip.show(shown, typed, window, cx);
        strip
    }

    fn mute_button(&self, bus: &Bus, muted: bool, enabled: bool) -> impl IntoElement + use<> {
        let label =
            if muted { t!("mixer.unmute", bus = &bus.name) } else { t!("mixer.mute", bus = &bus.name) };
        let glyph = if muted { Icon::SpeakerSlash } else { Icon::SpeakerHigh };
        // Both looks have a border and the same least height, so the button keeps its size.
        let button = if muted {
            filled("mute", color::STOP_BG, color::FG)
                .border_1()
                .border_color(rgb(color::STOP))
                .disabled(!enabled)
        } else {
            outline("mute", enabled)
        };
        let (store, id) = (self.store.clone(), bus.id.clone());
        div().flex_none().flex().flex_1().min_w_0().child(
            button
                .w_full()
                .h(space(7.0))
                .min_h_0()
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

    /// Opens the bus in the inspector, or closes it there; it tells how many of its effects are on, green.
    fn effects_button(&self, bus: &Bus, cx: &gpui_kit::App) -> impl IntoElement + use<> {
        let store = self.store.read(cx);
        let on = listed(bus, state_of(store, &bus.id)).iter().filter(|effect| effect.is_on()).count();
        let open = store.bus.as_deref() == Some(&bus.id);
        let count = (on > 0).then(|| div().text_color(rgb(color::GO)).child(on.to_string()));
        let (store, id) = (self.store.clone(), bus.id.clone());
        div().flex_none().flex().flex_1().min_w_0().child(
            outline("effects", true)
                .w_full()
                .h(space(7.0))
                .min_h_0()
                .p_0()
                .rounded(radius::MD)
                .toggled(open)
                .accessibility_label(t!("mixer.effects", bus = &bus.name))
                .with_tip(Tip::new(t!("mixer.effects_tip")))
                .on_click(move |_, _, cx| store.update(cx, |store, cx| store.inspect_bus(&id, cx)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space(1.0))
                        .text(text::XS)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t!("mixer.fx"))
                        .children(count),
                ),
        )
    }

    /// Whether a level of `bus` is on its way into the show: until it is there the bus differs only for a moment, which
    /// is not to be taken back.
    fn on_its_way(&self, bus: &str, cx: &gpui_kit::App) -> bool {
        self.store.read(cx).editing()
            && (self.sent.contains_key(bus) || self.drag.as_ref().is_some_and(|drag| drag.bus == bus))
    }

    /// The row that folds the lists of effects of all busses, in the strip of `bus`, from `left` on.
    fn fold(
        &self,
        bus: &Bus,
        left: f32,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bus = bus.id.clone();
        let toggle = cx.listener(move |this, e: &ClickEvent, _, cx| {
            let left = left + f32::from(this.scroll.offset().x);
            this.folded = Some(Folded { bus: bus.clone(), left, by_pointer: !e.is_keyboard() });
            let change = |layout: &mut Layout| {
                layout.bus_effects = !open;
                true
            };
            this.store.update(cx, |store, cx| store.change_layout(change, cx));
        });
        let label = div().min_w_0().truncate().child(t!("inspector.tab.effects"));
        fold_row("effects-fold", t!("mixer.effect_lists"), label, open, toggle, window, cx)
            .flex_none()
            .w_full()
            .h(px(effects::FOLD))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
    }

    /// After a click on the row that folds the lists: scrolls so that its strip is where it was, although those before
    /// it are wider or narrower now. `edges`: the left edges of the strips. Where scrolling is not enough there is slack
    /// for as long as the pointer is there, or a second click would hit something else.
    fn keep_in_place(&mut self, busses: &[Bus], edges: &[f32], view: f32) {
        let Some(folded) = self.folded.take() else { return };
        let Some(at) = busses.iter().position(|bus| bus.id == folded.bus) else { return };
        let (mut scrolled, slack) = Slack::keeping(edges[at], folded.left, view);
        if folded.by_pointer {
            self.slack = slack;
        } else {
            self.slack = Slack::default();
            scrolled = scrolled.min((edges[busses.len()] - view).max(0.0));
        }
        let offset = self.scroll.offset();
        self.scroll.set_offset(point(px(-scrolled), offset.y));
    }

    /// The strip of `bus`, the `at`th, from `left` on.
    fn draw(
        &mut self,
        bus: &Bus,
        at: usize,
        left: f32,
        plan: Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = state_of(self.store.read(cx), &bus.id);
        let muted = state.is_some_and(|state| state.muted);
        let has_effects = !listed(bus, state).is_empty();
        let mute = self.mute_button(bus, muted, self.store.read(cx).operated());
        let effects = self.effects_button(bus, cx);
        let buttons = div().flex_none().flex().w_full().gap(space(1.0)).child(effects).child(mute);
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
        let fold = has_effects.then(|| self.fold(bus, left, plan.open, window, cx));
        let list = (has_effects && plan.open).then(|| {
            let (store, id) = (self.store.clone(), bus.id.clone());
            let list = self.lists.entry(bus.id.clone());
            list.or_insert_with(|| cx.new(|cx| EffectList::new(store, id, cx))).clone()
        });
        let strip = self.strip(bus, window, cx);
        let number = div().flex_none().w_full().child(strip.number.clone());
        // Muted, the fader still says where the bus would be heard.
        let controls = strip.controls(cx);
        let frame = div()
            .id(("bus-strip", at))
            .role(Role::Group)
            .aria_label(SharedString::from(t!("mixer.name", bus = &bus.name)))
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(left))
            .w(px(plan.width(has_effects)))
            .p(px(GAP))
            .border_r_1()
            .border_color(rgb(color::LINE))
            .flex()
            .gap(px(GAP));
        let list = list.map(|list| div().min_h_0().child(list));
        let frame = match plan.shape {
            Shape::Stacked => {
                // Also under a bus without effects, so that the faders are all as high.
                let below = (plan.effects > 0.0).then(|| {
                    let below = div().flex().flex_none().flex_col().w_full().h(px(plan.effects));
                    below.children(fold).children(list.map(|list| list.flex_1()))
                });
                frame
                    .flex_col()
                    .items_center()
                    .child(name)
                    .child(controls.flex_1().min_h_0())
                    .child(number)
                    .child(buttons)
                    .children(below)
            }
            Shape::Under | Shape::Beside => {
                let (under, beside) = if plan.shape == Shape::Under { (list, None) } else { (None, list) };
                let effects = div().flex().flex_1().min_h_0().flex_col();
                let effects = effects.children(fold).children(under.map(|list| list.flex_1()));
                let column = div().flex().flex_1().min_w_0().flex_col().gap(px(GAP));
                frame
                    .child(column.child(name).child(number).child(buttons).child(effects))
                    .children(beside.map(|list| list.flex_none().w(px(effects::BESIDE)).h_full()))
                    .child(controls.h_full())
            }
        };
        frame.test_support().into_any_element()
    }

    /// All back to the saved levels, the busses, their channels.
    fn actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let busses = &self.store.read(cx).state.busses;
        let moved = busses.iter().any(|bus| {
            bus.muted
                || (bus.differs && !self.on_its_way(&bus.id, cx))
                || bus.effects.iter().any(|effect| effect.differs)
        });
        let open = |id: &'static str, glyph: Icon, name: String, tip: String, kind: DialogKind| {
            let store = self.store.clone();
            outline_icon(id, glyph, true)
                .accessibility_label(name)
                .with_tip(Tip::new(tip))
                .on_click(move |_, _, cx| store.update(cx, |store, cx| store.open_dialog(kind, cx)))
        };
        let reset =
            outline_icon("mixer-reset", Icon::ArrowCounterClockwise, moved && self.store.read(cx).operated())
                .accessibility_label(t!("mixer.reset_all"))
                .with_tip(Tip::new(t!("mixer.reset_all")))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sent.clear();
                    this.store.read(cx).control(Control::BusReset { bus: None });
                    cx.notify();
                }));
        let (busses, routing) = (t!("busses.title"), t!("mixer.routing"));
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .child(reset)
            .child(open("mixer-busses", Icon::PencilSimple, busses.clone(), busses, DialogKind::Busses))
            .child(open(
                "mixer-routing",
                Icon::SpeakerHifi,
                routing.clone(),
                routing,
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

fn state_of<'a>(store: &'a Store, bus: &str) -> Option<&'a BusState> {
    store.state.busses.iter().find(|state| state.id == bus)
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
            return frame.child(empty_note("mixer-none", t!("mixer.none")).test_support());
        };
        let size = self.size.unwrap_or_default();
        // Also those that are only heard.
        let store = self.store.read(cx);
        let counts = busses.iter().map(|bus| listed(bus, state_of(store, &bus.id)).len());
        let counts: Vec<usize> = counts.collect();
        let most = counts.iter().copied().max().unwrap_or(0);
        let plan = Plan::of(f32::from(size.height), most, self.store.read(cx).layout.bus_effects);
        let mut edges = vec![0.0];
        for count in counts {
            edges.push(edges[edges.len() - 1] + plan.width(count > 0));
        }
        self.keep_in_place(&busses, &edges, f32::from(size.width));
        let Slack { lead, width } = self.slack;
        edges.iter_mut().for_each(|edge| *edge += lead);
        let mut drawn: BTreeSet<usize> =
            in_view(-f32::from(self.scroll.offset().x), f32::from(size.width), &edges).collect();
        // What has the focus or is dragged stays drawn wherever the strips are scrolled, or it would lose it.
        drawn.extend(busses.iter().enumerate().filter_map(|(at, bus)| {
            let strip = self.strips.get(&bus.id)?;
            strip.is_held(window, cx).then_some(at)
        }));
        let strips: Vec<_> = if self.size.is_some() {
            drawn.into_iter().map(|at| self.draw(&busses[at], at, edges[at], plan, window, cx)).collect()
        } else {
            // The first frame only measures.
            Vec::new()
        };
        let content =
            div().relative().flex_none().h_full().w(px(edges[busses.len()].max(width))).children(strips);
        // A wheel scrolls them sideways: there is nothing above or below.
        let scroller = div()
            .id("mixer-scroll")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over && this.slack != Slack::default() {
                    this.slack = Slack::default();
                    cx.notify();
                }
            }))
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
