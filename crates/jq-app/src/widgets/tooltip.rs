//! Tooltips: a text, line breaks kept, and optionally a shortcut as a key (`Kbd`), on a side of the trigger (`side`,
//! default top), centred on it, 6 px off, flipped when it does not fit and kept inside the window. Placement is
//! gpui-base's [`Positioner`], the one gpui-component's tooltips use; their overlay
//! ([`gpui_kit::base::TooltipOverlay`]) keeps a tooltip 300 ms after the pointer left and slides it between triggers,
//! so the timing here is our own:
//!
//! - The pointer rests 500 ms on a trigger: the tooltip opens and fades in, sliding 8 px from the trigger's side
//!   (150 ms).
//! - While one is open, and for 300 ms after one closed, another trigger opens its tooltip at once, without the enter
//!   animation.
//! - Leaving the trigger or pressing it closes the tooltip: it fades out where it was (150 ms), also while the next one
//!   is already shown.
//!
//! `element.with_tip(Tip::new(text).keys("Strg + S").side(Side::Bottom))` on a stateful element or a button; each
//! window draws its tooltips with [`layer`] (the main window's root does). A disabled button shows none (it gets no
//! hover).

use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use super::{Button, kbd};
use gpui_kit::base::{Easing, Placement, Positioner, Tooltip};
use gpui_kit::prelude::*;
use gpui_kit::{
    AbsoluteLength, Animation, AnimationExt, AnyElement, App, Bounds, Context, DefiniteLength, Div, Edges,
    Entity, Global, GlobalElementId, MouseButton, Pixels, SharedString, Stateful, Task, TestSupportExt,
    Window, WindowId, canvas, deferred, div, px, rgb,
};

use crate::theme::{color, radius, space, text};

/// The distance from the trigger.
const SIDE_OFFSET: Pixels = px(6.0);
/// How long a tooltip fades in or out.
const FADE: Duration = Duration::from_millis(150);
/// How far it slides in.
const SLIDE: f32 = 8.0;
/// How long the pointer rests on a control before its tooltip shows.
const DELAY: Duration = Duration::from_millis(500);
/// How long after a tooltip closed another opens at once.
const SKIP_DELAY: Duration = Duration::from_millis(300);
/// Above the content and its popups, like gpui-base's tooltips.
const PRIORITY: usize = 200;

/// Where a tooltip sits relative to its trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Top,
    Bottom,
    Right,
}

impl Side {
    fn placement(self) -> Placement {
        match self {
            Side::Top => Placement::Top,
            Side::Bottom => Placement::Bottom,
            Side::Right => Placement::Right,
        }
    }
}

/// A tooltip: text, shortcut and side.
#[derive(Clone)]
pub struct Tip {
    text: SharedString,
    keys: Option<SharedString>,
    side: Side,
}

impl Tip {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), keys: None, side: Side::Top }
    }

    /// The shortcut, shown as a key after the text ("Strg + S"); empty: none.
    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into()).filter(|keys| !keys.is_empty());
        self
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }
}

/// A trigger as last drawn: who it is, whether it still is, where.
#[derive(Clone, Default)]
struct Trigger {
    id: Option<GlobalElementId>,
    /// Dies with the frame that no longer draws the trigger.
    alive: Weak<()>,
    bounds: Bounds<Pixels>,
}

/// Keeps the trigger's [`Trigger::alive`] while it is drawn.
#[derive(Default)]
struct Alive(Rc<()>);

/// Gives a stateful element or a button a [`Tip`].
pub trait TipExt: InteractiveElement + ParentElement + Sized {
    /// Calls `listener` when the pointer enters (`true`) or leaves the element.
    fn on_pointer_over(self, listener: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self;

    /// How far the element's box reaches beyond where its children are laid out.
    fn outset(&mut self) -> Edges<Pixels> {
        Edges::default()
    }

    fn with_tip(mut self, tip: Tip) -> Self {
        let outset = self.outset();
        let trigger = Rc::new(std::cell::RefCell::new(Trigger::default()));
        let measured = trigger.clone();
        let measure = canvas(
            move |bounds, window, _| {
                let id = window.with_global_id("tip-trigger".into(), |id, _| id.clone());
                let alive = window.with_element_state(&id, |alive: Option<Alive>, _| {
                    let alive = alive.unwrap_or_default();
                    (Rc::downgrade(&alive.0), alive)
                });
                *measured.borrow_mut() = Trigger { id: Some(id), alive, bounds };
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top(-outset.top)
        .bottom(-outset.bottom)
        .left(-outset.left)
        .right(-outset.right);
        let hovered = trigger.clone();
        self.child(measure)
            .on_pointer_over(move |hovered_now, window, cx| {
                let trigger = hovered.borrow().clone();
                let layer = layer(window, cx);
                layer.update(cx, |layer, cx| {
                    if *hovered_now {
                        layer.enter(trigger, tip.clone(), window, cx);
                    } else {
                        layer.leave(&trigger, cx);
                    }
                });
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let trigger = trigger.borrow().clone();
                layer(window, cx).update(cx, |layer, cx| layer.leave(&trigger, cx));
            })
    }
}

impl TipExt for Stateful<Div> {
    fn on_pointer_over(self, listener: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover(listener)
    }
}

/// A button lays its children out in a row inside its border and padding.
impl TipExt for Button {
    fn on_pointer_over(self, listener: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover(listener)
    }

    fn outset(&mut self) -> Edges<Pixels> {
        let style = self.style();
        let border = |width: Option<AbsoluteLength>| match width {
            Some(AbsoluteLength::Pixels(width)) => width,
            _ => Pixels::ZERO,
        };
        let padding = |length: Option<DefiniteLength>| match length {
            Some(DefiniteLength::Absolute(AbsoluteLength::Pixels(length))) => length,
            _ => Pixels::ZERO,
        };
        let (widths, paddings) = (&style.border_widths, &style.padding);
        Edges {
            top: border(widths.top) + padding(paddings.top),
            right: border(widths.right) + padding(paddings.right),
            bottom: border(widths.bottom) + padding(paddings.bottom),
            left: border(widths.left) + padding(paddings.left),
        }
    }
}

/// An open or closing tooltip.
#[derive(Clone)]
struct Shown {
    trigger: Trigger,
    tip: Tip,
    /// Opened after the delay (it animates in), not at once.
    delayed: bool,
    /// Tells tooltips apart (element ids, the end of a fade-out).
    serial: usize,
}

/// A window's tooltips: the open one, those fading out, a pending open; the provider's skip-delay.
#[derive(Default)]
pub struct TipLayer {
    open: Option<Shown>,
    closing: Vec<Shown>,
    pending: Option<(Option<GlobalElementId>, Task<()>)>,
    /// Another trigger opens at once until then.
    skip_until: Option<Instant>,
    serial: usize,
}

impl TipLayer {
    fn next_serial(&mut self) -> usize {
        self.serial += 1;
        self.serial
    }

    fn enter(&mut self, trigger: Trigger, tip: Tip, window: &mut Window, cx: &mut Context<Self>) {
        if trigger.id.is_none() || self.open.as_ref().is_some_and(|open| open.trigger.id == trigger.id) {
            return;
        }
        let now = cx.background_executor().now();
        let skip = self.open.is_some() || self.skip_until.is_some_and(|until| now < until);
        if skip {
            self.show(trigger, tip, false, cx);
            return;
        }
        let id = trigger.id.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let _ = this.update(cx, |this, cx| {
                this.pending = None;
                this.show(trigger, tip, true, cx);
            });
        });
        self.pending = Some((id, task));
    }

    fn show(&mut self, trigger: Trigger, tip: Tip, delayed: bool, cx: &mut Context<Self>) {
        self.close(cx);
        let serial = self.next_serial();
        self.open = Some(Shown { trigger, tip, delayed, serial });
        cx.notify();
    }

    fn leave(&mut self, trigger: &Trigger, cx: &mut Context<Self>) {
        if self.pending.as_ref().is_some_and(|(id, _)| *id == trigger.id) {
            self.pending = None;
        }
        if self.open.as_ref().is_some_and(|open| open.trigger.id == trigger.id) {
            self.close(cx);
        }
    }

    /// Fades the open tooltip out; the next one within the skip delay opens at once.
    fn close(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.take() else {
            return;
        };
        self.skip_until = Some(cx.background_executor().now() + SKIP_DELAY);
        let serial = open.serial;
        self.closing.push(open);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = this.update(cx, |this, cx| {
                this.closing.retain(|closing| closing.serial != serial);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for TipLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A trigger that is gone (a button that disappeared) takes its tooltip along.
        if self.open.as_ref().is_some_and(|open| open.trigger.alive.upgrade().is_none()) {
            self.close(cx);
        }
        let closing = self.closing.iter().map(|shown| {
            let side = shown.tip.side;
            let content = popup(&shown.tip, "tip-closing").with_animation(
                ("tip-out", shown.serial),
                fade(),
                |this, delta| this.opacity(1.0 - delta),
            );
            positioned(&shown.trigger, side, content.into_any_element())
        });
        let open = self.open.as_ref().map(|shown| {
            let side = shown.tip.side;
            let content = popup(&shown.tip, "tip");
            let content = if shown.delayed {
                content
                    .with_animation(("tip-in", shown.serial), fade(), move |this, delta| {
                        let slide = px(SLIDE * (1.0 - delta));
                        let this = this.opacity(delta);
                        match side {
                            Side::Bottom => this.top(-slide),
                            Side::Top => this.top(slide),
                            Side::Right => this.left(-slide),
                        }
                    })
                    .into_any_element()
            } else {
                content.into_any_element()
            };
            positioned(&shown.trigger, side, content)
        });
        deferred(div().children(closing).children(open)).with_priority(PRIORITY)
    }
}

/// A tooltip that stays open next to `bounds` while it is drawn (the "Go to" field's message about a missing cue),
/// without the pointer or the delay; the caller measures the trigger.
pub fn pinned(bounds: Bounds<Pixels>, tip: &Tip) -> impl IntoElement {
    let trigger = Trigger { bounds, ..Trigger::default() };
    deferred(positioned(&trigger, tip.side, popup(tip, "tip-pinned").into_any_element()))
        .with_priority(PRIORITY)
}

fn fade() -> Animation {
    Animation::new(FADE).with_easing(|delta| Easing::Ease.sample(delta))
}

fn positioned(trigger: &Trigger, side: Side, content: AnyElement) -> Positioner {
    Positioner::side(trigger.bounds)
        .margin(px(0.0))
        .placement(side.placement())
        .offset(SIDE_OFFSET)
        .child(content)
}

/// The tooltip itself: at most 320 px wide, `radius::MD`, bordered in `input` on `popover`, its text centred in
/// `text::XS` on snug lines, an extra large shadow; the shortcut after it as a key cap ([`kbd`]) in
/// `fg_2`.
fn popup(tip: &Tip, id: &'static str) -> Tooltip {
    let content = div()
        .id(id)
        .max_w(px(320.0))
        .rounded(radius::MD)
        .border_1()
        .border_color(rgb(color::INPUT))
        .bg(rgb(color::POPOVER))
        .px(space(2.5))
        .py(space(1.5))
        .shadow(crate::theme::shadow::xl())
        .text_size(text::XS.size)
        .line_height(px(16.5))
        .text_color(rgb(color::FOREGROUND))
        .font_weight(gpui_kit::FontWeight::NORMAL)
        .flex()
        .items_center()
        .gap(space(1.5))
        .child(
            // Shrinks to the width left, so a long text wraps inside the 320 px.
            div().flex_shrink(1.0).min_w_0().flex().flex_col().items_center().children(
                tip.text
                    .split('\n')
                    .map(|line| div().max_w_full().text_center().whitespace_normal().child(line.to_owned())),
            ),
        )
        .when_some(tip.keys.clone(), |this, keys| this.child(kbd(keys).text_color(rgb(color::FG_2))))
        .test_support();
    // A wrapper for the animations (the test hook above changes the element's type), which is also the tooltip's
    // node for accessibility clients (`Role::Tooltip`).
    Tooltip::new(format!("{id}-role")).relative().child(content)
}

/// The tooltips of each window.
#[derive(Default)]
struct Layers(HashMap<WindowId, Entity<TipLayer>>);

impl Global for Layers {}

/// Closes the open tooltip of `window` and drops one about to open (a drag starts: the trigger's tooltip would
/// follow it around).
pub fn hide(window: &Window, cx: &mut App) {
    layer(window, cx).update(cx, |layer, cx| {
        layer.pending = None;
        layer.close(cx);
    });
}

/// The tooltip layer of `window`; its root draws it (`.child(layer(window, cx))`).
pub fn layer(window: &Window, cx: &mut App) -> Entity<TipLayer> {
    let id = window.window_handle().window_id();
    if let Some(layer) = cx.default_global::<Layers>().0.get(&id) {
        return layer.clone();
    }
    let layer = cx.new(|_| TipLayer::default());
    // Those of closed windows go (a panel's window is a new one each time it opens).
    let open: HashSet<WindowId> = cx.windows().iter().map(|window| window.window_id()).collect();
    let layers = &mut cx.global_mut::<Layers>().0;
    layers.retain(|id, _| open.contains(id));
    layers.insert(id, layer.clone());
    layer
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Bounds, ElementId, TestAppContext};

    use super::*;

    struct Triggers;

    impl Render for Triggers {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .gap(px(10.0))
                .pl(px(300.0))
                .pt(px(100.0))
                .children((0..2usize).map(|i| {
                    div()
                        .id(("trigger", i))
                        .size(px(28.0))
                        .with_tip(Tip::new("Tip").keys("Ctrl + S").side(Side::Bottom))
                        .test_support()
                }))
                .child(div().id("away").size(px(28.0)).test_support())
                .child(layer(window, cx))
        }
    }

    fn bounds_of(
        cx: &mut TestAppContext,
        window: gpui_kit::AnyWindowHandle,
        id: &'static str,
    ) -> Option<Bounds<Pixels>> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).map(|found| found.bounds())
        })
        .unwrap()
    }

    fn hover(cx: &mut TestAppContext, window: gpui_kit::AnyWindowHandle, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(window, |_, window, cx| window.hover(id, cx)).unwrap();
        cx.run_until_parked();
    }

    /// After the delay the tooltip shows below its trigger, centred, 6 px off; not before.
    #[gpui_kit::test]
    fn opens_after_the_delay_under_its_trigger(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window: gpui_kit::AnyWindowHandle = cx.add_window(|_, _| Triggers).into();
        bounds_of(cx, window, "away");
        hover(cx, window, ("trigger", 0usize));
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        assert!(bounds_of(cx, window, "tip").is_none(), "not before 500 ms");
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        // The enter animation has run its course.
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        let tip = bounds_of(cx, window, "tip").expect("open");
        let trigger =
            cx.update_window(window, |_, window, _| window.find(("trigger", 0usize)).bounds()).unwrap();
        assert!((tip.center().x - trigger.center().x).abs() < px(1.0), "{tip:?} {trigger:?}");
        assert_eq!(tip.top() - trigger.bottom(), SIDE_OFFSET, "{tip:?} {trigger:?}");
    }

    /// Moving to the next trigger shows its tooltip at once while the first one fades out; after the skip delay
    /// the full delay applies again.
    #[gpui_kit::test]
    fn the_next_trigger_skips_the_delay(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window: gpui_kit::AnyWindowHandle = cx.add_window(|_, _| Triggers).into();
        bounds_of(cx, window, "away");
        hover(cx, window, ("trigger", 0usize));
        cx.executor().advance_clock(Duration::from_millis(800));
        cx.run_until_parked();
        let first = bounds_of(cx, window, "tip").expect("open");
        hover(cx, window, ("trigger", 1usize));
        let second = bounds_of(cx, window, "tip").expect("opens at once");
        assert!(second.left() > first.left());
        assert!(bounds_of(cx, window, "tip-closing").is_some(), "the first one fades out");
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        assert!(bounds_of(cx, window, "tip-closing").is_none());
        // Away, past the skip delay: the full delay again.
        hover(cx, window, "away");
        assert!(bounds_of(cx, window, "tip").is_none(), "leaving closes");
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        hover(cx, window, ("trigger", 0usize));
        assert!(bounds_of(cx, window, "tip").is_none(), "waits again");
    }

    /// The pointer leaving the window (onto another one) closes the tooltip, though it never left the trigger
    /// inside the window.
    #[gpui_kit::test]
    fn leaving_the_window_closes_it(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window: gpui_kit::AnyWindowHandle = cx.add_window(|_, _| Triggers).into();
        bounds_of(cx, window, "away");
        hover(cx, window, ("trigger", 0usize));
        cx.executor().advance_clock(Duration::from_millis(800));
        cx.run_until_parked();
        assert!(bounds_of(cx, window, "tip").is_some(), "open");
        gpui_kit::VisualTestContext::from_window(window, cx)
            .simulate_event(gpui_kit::MouseExitEvent::default());
        assert!(bounds_of(cx, window, "tip").is_none(), "closed");
    }

    /// A closed window's layer goes when another window gets its own.
    #[gpui_kit::test]
    fn closed_windows_leave_no_layer(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        for _ in 0..3 {
            let window: gpui_kit::AnyWindowHandle = cx.add_window(|_, _| Triggers).into();
            bounds_of(cx, window, "away");
            assert_eq!(cx.update(|cx| cx.global::<Layers>().0.len()), 1);
            cx.update_window(window, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
        }
    }
}
