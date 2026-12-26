//! The inspector of a bus, opened by "FX" on its strip in the mixer: its name and its chain of effects, edited by the
//! same view as a cue's ([`super::effects`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Pixels, ScrollHandle, Subscription, TestSupportExt,
    WeakEntity, Window, div, px, rgb,
};
use jq_backend::session::EditOp;
use jq_show::{Bus, Chain};

use super::board::head;
use super::effects::{ChainView, Chains, Change, Owner, chain_notes};
use super::rows::{Rows, Setter};
use crate::i18n::t;
use crate::store::Store;
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{
    HoverBar, TextField, badge, hint, in_step_run, measured_width, new_step_run, scroll_area, step_run,
};

/// The panel's padding on both sides together.
const PADDING: Pixels = px(32.0);

pub struct BusBody {
    store: Entity<Store>,
    id: String,
    /// The bus as the fields show it: with what was sent and is not yet in the show.
    draft: Option<Bus>,
    /// The edits of the chain on their way. Until the show has them, it does not say what the fields show.
    sent: usize,
    /// The newest chain of a value being dragged, to be sent once the one before has arrived: every edit makes a new
    /// view of the show, so they must not pile up.
    next: Option<(Chain, u64)>,
    /// The run of the value being dragged, all of it one undo step.
    drag: Option<u64>,
    locked: bool,
    chain: Entity<ChainView>,
    scroll: ScrollHandle,
    bar: HoverBar,
    width: Option<Pixels>,
    _subscription: Subscription,
}

fn found(store: &Store, id: &str) -> Option<Bus> {
    store.show.as_ref()?.view.show.bus(id).cloned()
}

impl BusBody {
    pub fn new(store: Entity<Store>, id: String, cx: &mut Context<Self>) -> Self {
        let _subscription = cx.observe(&store, |this, store, cx| {
            let (bus, locked) = {
                let store = store.read(cx);
                (found(store, &this.id), store.locked())
            };
            this.locked = locked;
            this.follow(bus);
            cx.notify();
        });
        let (draft, locked) = (found(store.read(cx), &id), store.read(cx).locked());
        Self {
            chain: cx.new({
                let store = store.clone();
                |_| ChainView::new(store)
            }),
            store,
            id,
            draft,
            sent: 0,
            next: None,
            drag: None,
            locked,
            scroll: ScrollHandle::new(),
            bar: HoverBar::default(),
            width: None,
            _subscription,
        }
    }

    /// Takes the bus as the show has it; its chain only when nothing of it is on its way. Keeps the last when it is gone
    /// (the body about to go).
    fn follow(&mut self, bus: Option<Bus>) {
        let Some(mut bus) = bus else { return };
        if self.sent > 0
            && let Some(draft) = self.draft.take()
        {
            bus.effects = draft.effects;
        }
        self.draft = Some(bus);
    }

    /// Changes the chain. While a value is dragged (`live`) it is heard as it goes.
    fn write(&mut self, change: Change, live: bool, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_mut().filter(|_| !self.locked) else { return };
        change(&mut draft.effects);
        let effects = draft.effects.clone();
        let run = if live {
            Some(*self.drag.get_or_insert_with(|| new_step_run(cx)))
        } else {
            self.drag.take().or(step_run(cx))
        };
        cx.notify();
        match run.filter(|_| live && self.sent > 0) {
            Some(run) => self.next = Some((effects, run)),
            None => {
                self.next = None;
                self.sent += 1;
                let (this, id) = (cx.weak_entity(), self.id.clone());
                self.store.update(cx, |store, cx| send(this, id, effects, run, store, cx));
            }
        }
    }

    /// An edit of the chain has arrived in the show, or was refused: what is to be sent now.
    fn arrived(&mut self, refused: bool, bus: Option<Bus>) -> Option<(Chain, u64)> {
        self.sent = self.sent.saturating_sub(1);
        let next = self.next.take().filter(|_| !refused);
        if next.is_some() {
            self.sent += 1;
        } else {
            self.follow(bus);
        }
        next
    }

    /// Names the bus; without a name it keeps the one it has.
    fn rename(&mut self, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        let Some(mut busses) = self.store.read(cx).show.as_ref().map(|show| show.view.show.busses.clone())
        else {
            return;
        };
        let Some(bus) = busses.iter_mut().find(|bus| bus.id == self.id) else { return };
        cx.notify();
        if name.is_empty() || name == bus.name {
            return;
        }
        bus.name.clone_from(&name);
        if let Some(draft) = &mut self.draft {
            draft.name = name;
            bus.effects.clone_from(&draft.effects);
        }
        let (this, id) = (cx.weak_entity(), self.id.clone());
        let refused = move |store: &mut Store, cx: &mut Context<Store>| {
            let bus = found(store, &id);
            let _ = this.update(cx, |this, cx| {
                this.follow(bus);
                cx.notify();
            });
        };
        self.store.update(cx, |store, cx| {
            store.edit_or(EditOp::SetBusses { busses }, |_, _| {}, refused, cx);
        });
    }

    fn header(&self, bus: &Bus, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let label = t!("busses.name");
        let name = window.use_keyed_state("bus-name", cx, {
            let label = label.clone();
            move |window, cx| TextField::new(label, window, cx)
        });
        let this = cx.weak_entity();
        name.update(cx, |field, cx| {
            field.set_name(label, cx);
            field.on_change(move |typed, _, cx| {
                let _ = this.update(cx, |this, cx| this.rename(typed, cx));
            });
            field.configure(String::new(), false, window, cx);
            field.show(&bus.name, self.locked, window, cx);
        });
        head()
            .gap(space(2.0))
            .child(div().min_w_0().font_weight(FontWeight::MEDIUM).child(name))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space(2.0))
                    .h(space(7.0))
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(badge("bus-type", t!("field.bus"), color::MUTED_FOREGROUND).test_support()),
            )
            .into_any_element()
    }
}

/// Sends the chain of the bus `id`, and after it what `this` was given meanwhile. From the store, as the answer comes
/// there.
fn send(
    this: WeakEntity<BusBody>,
    id: String,
    effects: Chain,
    run: Option<u64>,
    store: &Store,
    cx: &mut Context<Store>,
) {
    let op = EditOp::SetBusEffects { bus: id.clone(), effects };
    let answered = move |refused: bool| {
        let (this, id) = (this.clone(), id.clone());
        move |store: &mut Store, cx: &mut Context<Store>| {
            let bus = found(store, &id);
            let next = this.update(cx, |body, cx| {
                cx.notify();
                body.arrived(refused, bus)
            });
            if let Ok(Some((effects, run))) = next {
                send(this, id, effects, Some(run), store, cx);
            }
        }
    };
    in_step_run(run, cx, |cx| store.edit_or(op, answered(false), answered(true), cx));
}

impl Render for BusBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(bus) = self.draft.clone() else {
            return div().into_any_element();
        };
        let rows = Rows {
            narrow: self.width.is_some_and(|width| Rows::narrow_at(width - PADDING)),
            linked: false,
            locked: self.locked,
            // The chain writes into the bus, not into a cue.
            setter: Setter::new(|_, _, _| {}, |_, _| {}),
            reveal: None,
            places: Rc::new(RefCell::new(HashMap::new())),
            store: self.store.clone(),
        };
        let this = cx.weak_entity();
        let write = move |change: Change, live: bool, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.write(change, live, cx));
        };
        let chains = vec![bus.effects.clone()];
        let notes = chain_notes(&chains, false, !bus.effects.is_empty());
        let owner = Owner::Bus(self.id.clone());
        let chains = Chains { owner, chains, write: Rc::new(write), notes, state: None };
        self.chain.update(cx, |view, _| view.show(chains, rows));
        let header = self.header(&bus, window, cx);
        let panel = div()
            .flex()
            .flex_col()
            .gap(space(3.0))
            .px(space(4.0))
            .pb(space(4.0))
            .pt(space(3.0))
            .child(hint(t!("effects.bus_hint")))
            .child(self.chain.clone());
        let area = scroll_area(
            div()
                .id("bus-inspector-area")
                .flex_1()
                .child(measured_width(|this: &mut Self| &mut this.width, cx)),
            &self.scroll,
            &self.bar,
            |this: &mut Self| &mut this.bar,
            div().id("bus-inspector-scroll").child(panel),
            cx,
        );
        div().flex().flex_col().flex_1().min_h_0().child(header).child(area).into_any_element()
    }
}
