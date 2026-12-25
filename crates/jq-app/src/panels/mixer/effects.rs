//! The effects of a bus in its strip, in the order of its chain: each a row that switches it on or off, in the show in
//! edit mode, live in show mode. The row tells what is heard now: how much of an effect that is faded in or out, a dot
//! where that is not what is saved, and at its foot what a compressor or limiter takes away.

use std::collections::HashMap;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Entity, ScrollHandle, TestSupportExt, Window, div, px, rgb};
use jq_backend::session::EditOp;
use jq_core::{Control, EffectState, MeterOf};
use jq_show::{Bus, Effect, EffectId, EffectRef, EffectType};

use crate::assets::Icon;
use crate::control::{effect_label, effect_name};
use crate::i18n::t;
use crate::meters::ReductionMeter;
use crate::store::Store;
use crate::theme::{StyleExt, color, radius, space, text};
use crate::widgets::{HoverBar, Tip, TipExt, ghost_with, icon, scroll_area};

/// The height of a row, and of the one that folds the list.
pub const ROW: f32 = 24.0;
pub const FOLD: f32 = 20.0;
/// The width of a list beside the column with the row that folds it.
pub const BESIDE: f32 = 116.0;

/// An effect as its row shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub on: bool,
    /// How much of it is heard (percent), while that is neither all nor nothing.
    pub share: Option<u32>,
    /// What is heard is not what is saved.
    pub differs: bool,
    pub tip: String,
}

impl Look {
    /// `now`: as the state tells it; before the first one it is as saved.
    pub fn of(name: &str, effect: &Effect, now: Option<&EffectState>) -> Self {
        let on = !now.map_or(effect.off, |now| now.off);
        let share = now.map_or(0.0, |now| now.share * 100.0).round() as u32;
        let share = Some(share).filter(|share| (1..100).contains(share));
        let differs = now.is_some_and(|now| now.differs);
        let word = |on: bool| if on { t!("effects.is_on") } else { t!("effects.is_off") };
        let state = match share {
            Some(share) => t!("mixer.effect_share", share = share),
            None => word(on),
        };
        let mut tip = format!("{name}: {state}");
        if differs {
            let why = if on == effect.off {
                t!("mixer.effect_differs", saved = word(!effect.off))
            } else {
                t!("mixer.effect_moved")
            };
            tip = format!("{tip}\n{why}");
        }
        Self { on, share, differs, tip }
    }
}

pub struct EffectList {
    store: Entity<Store>,
    bus: String,
    scroll: ScrollHandle,
    bar: HoverBar,
    /// What its compressors and limiters take away.
    meters: HashMap<EffectId, Entity<ReductionMeter>>,
}

impl EffectList {
    pub fn new(store: Entity<Store>, bus: String, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let (scroll, bar) = (ScrollHandle::new(), HoverBar::default());
        Self { store, bus, scroll, bar, meters: HashMap::new() }
    }

    fn meter(&mut self, effect: &Effect, cx: &mut Context<Self>) -> Option<Entity<ReductionMeter>> {
        if !matches!(effect.kind.of(), EffectType::Compressor | EffectType::Limiter) {
            return None;
        }
        let of = MeterOf::BusEffect(self.bus.clone(), effect.id);
        let meter = self.meters.entry(effect.id);
        Some(meter.or_insert_with(|| cx.new(|cx| ReductionMeter::new(of, cx).slim())).clone())
    }

    /// Switches an effect `off` or on, saved or only heard.
    fn switch(&self, effect: EffectId, off: bool, cx: &mut Context<Self>) {
        let bus = self.bus.clone();
        self.store.update(cx, |store, cx| {
            if store.editing() {
                store.edit(EditOp::SetBusEffectOff { bus, effect, off }, |_, _| {}, cx);
            } else {
                store.control(Control::BusEffectOff { bus, effect, off: Some(off) });
            }
        });
    }

    fn row(
        &mut self,
        at: usize,
        bus: &Bus,
        now: Option<&EffectState>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let effect = &bus.effects[at];
        let named = EffectRef::of(&bus.effects, effect.id).unwrap_or(EffectRef::first(effect.kind.of()));
        let name = effect_name(named);
        let look = Look::of(&name, effect, now);
        let (id, on) = (effect.id, look.on);
        let share = look.share.map(|share| {
            div().flex_none().ml_auto().mono().text_color(rgb(color::FADE)).child(format!("{share}\u{202f}%"))
        });
        // At the corner of the switch: beside the name there is no room for it.
        let dot = (look.differs && look.share.is_none()).then(|| {
            let dot = div().absolute().top(px(-2.0)).right(px(-2.0)).size(px(6.0));
            dot.rounded(radius::FULL).bg(rgb(color::FADE))
        });
        // The number stays where the name is cut off, or two of a kind would look alike.
        let number = (named.number > 1).then(|| div().flex_none().child(named.number.to_string()));
        let content = div()
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(space(1.0))
            .text(text::XS)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .relative()
                    .text_color(rgb(if on { color::GO } else { color::DIM }))
                    .child(icon(Icon::Power, px(12.0)))
                    .children(dot),
            )
            .child(div().min_w_0().truncate().child(effect_label(named.kind)))
            .children(number)
            .children(share);
        let button = ghost_with("effect-switch", true, if on { color::FG } else { color::MUTED_FOREGROUND })
            .w_full()
            .h(px(ROW))
            .px(space(0.5))
            .rounded(radius::SM)
            .ring_offset(-2.0)
            .toggled(on)
            .accessibility_label(t!("effects.on", effect = &name))
            .with_tip(Tip::new(look.tip))
            .on_click(cx.listener(move |this, _, _, cx| this.switch(id, on, cx)))
            .child(content);
        let meter = self.meter(effect, cx).filter(|_| on);
        div()
            .id(("bus-effect", at))
            .relative()
            .flex_none()
            .w_full()
            .child(button)
            .children(meter.map(|meter| {
                div().absolute().bottom_0().left(space(0.5)).right(space(0.5)).h(px(2.0)).child(meter)
            }))
            .test_support()
    }
}

impl Render for EffectList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let bus = super::bus_of(store, &self.bus).cloned();
        let state = store.state.busses.iter().find(|state| state.id == self.bus).cloned();
        let rows: Vec<_> =
            bus.iter().flat_map(|bus| (0..bus.effects.len()).map(move |at| (bus, at))).collect();
        if let Some(bus) = &bus {
            self.meters.retain(|id, _| bus.effects.iter().any(|effect| effect.id == *id));
        }
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(bus, at)| {
                let id = bus.effects[at].id;
                let now = state.as_ref().and_then(|state| state.effects.iter().find(|now| now.id == id));
                self.row(at, bus, now, cx)
            })
            .collect();
        scroll_area(
            div().id("bus-effects").size_full(),
            &self.scroll,
            &self.bar,
            |this: &mut Self| &mut this.bar,
            div().id("bus-effect-rows").flex().flex_col().children(rows),
            cx,
        )
        .test_support()
    }
}
