//! Modal dialogs: a dimmed overlay (black at 55 %) over the window ([`window_frame`]: on Linux not the shadow drawn
//! around it) and a box in its middle (440 px wide unless a dialog
//! asks for another, at most the window less 32 px; `radius::XL`, bordered, on `card`, a large shadow) with a header
//! (title and the × button, a line under it), its content and a footer of buttons (a line over it).
//!
//! Opening, the overlay fades in and the box fades in growing from 95 % about its middle, its shadow after it
//! (`widgets::reveal`, 100 ms); closing plays the same backwards, the dialog no longer taking input.
//!
//! The opening's clock starts once the dialog's first frame is drawn, not with GPUI's `with_animation`: that one
//! starts before the dialog's view renders, and a large dialog's first frame (the settings) can take the whole
//! 100 ms, so the dialog would appear at once. Both clocks are the executor's, which tests advance.
//!
//! How to use one:
//!
//! - A dialog is a view implementing [`DialogView`] (and `EventEmitter<DismissEvent>`): its accessible name, the
//!   element the focus starts on, what a request to close does (×, Esc where the settings say so, a click on the
//!   overlay; an edit dialog asks about unsaved changes first) and whether it is a question (no ×, no closing by the
//!   overlay).
//! - It renders its box with [`dialog_box`] and the parts [`dialog_header`] (with [`close_button`]),
//!   [`dialog_body`] (a scrolling area with the hover scrollbar), [`dialog_description`] and [`dialog_footer`].
//! - It is opened with [`DialogHost::open`] on the window's host (`crate::dialogs::open` for the app's dialogs) and
//!   closes itself by emitting `DismissEvent`; the host then gives the focus back to where it was.
//!
//! The host is a child of the main view, so its dialogs are inside the main view's dispatch path: the window's global
//! keys (`root`, `keys`) still see every key, and GO and panic keep working while a dialog is open. With
//! `settings.escape = "close_first"` Esc asks the topmost dialog to close ([`DialogHost::escape`]), otherwise Esc stays
//! a panic and the dialog stays open; a question closes on Esc only when it names an answer for it.
//!
//! Drawn like gpui-base's unstyled `Dialog` / `AlertDialog` (role, modal flag, name, focus trap: Tab and Shift-Tab stay
//! inside), but not with them: up to gpui-base 1.0 they painted at a fixed priority under every popup
//! (`POPUP_PRIORITY`), so a popover or menu open under a dialog (the show menu under the level-limits question) was
//! drawn over its overlay and kept taking presses. Since 1.1 they paint above it; the stacking here does not need that. gpui-component's styled `Dialog` is not
//! used either: it opens only in Root's own dialog layer, outside the main view (the window's keys would not see GO
//! while it has the focus), lays out title, content and footer with its own paddings and gaps instead of a bordered
//! header and footer, sits at a tenth of the window's height instead of its middle, and names its × "Close" in English.
//!
//! What has to stay in reach whatever is open (the bar of the two computers) is left free: [`DialogHost::spare`].
//!
//! Stacking: a dialog covers, dims and takes the pointer from all that was open before it, popovers and other dialogs,
//! and what opens inside it lies above it. GPUI paints deferred elements by priority and, within one priority, in the
//! order they were deferred; it lays out (and hit-tests, the last on top) one depth of nesting after the other. So a
//! dialog paints at `POPUP_PRIORITY` too and is deferred once more for each dialog below it ([`nested`]): a popover in
//! the dialog below (one deeper than that dialog) comes before it, a popover in the main view before the first. A menu
//! does not stay open under a new dialog (a menu closes when the focus leaves it), it closes ([`opened`]); a popover
//! stays, inert, and is not closed by presses in the dialog over it ([`covers`]).

use super::scroll_scope;
use std::any::TypeId;
use std::rc::Rc;
use std::time::Instant;

use super::Button;
use gpui_kit::base::{FocusTrapElement, POPUP_PRIORITY};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Bounds, Context, DismissEvent, Div, ElementId, Entity, EntityId, EventEmitter,
    FocusHandle, FontWeight, Global, MouseButton, Pixels, Render, Role, ScrollHandle, SharedString, Stateful,
    Subscription, TestSupportExt, Window, anchored, deferred, div, point, px, rgb, size,
};

use super::menu::shadow_2xl;
use super::{HoverBar, HoverBarExt, ghost, reveal, smooth_wheel};
use crate::assets::Icon;
use crate::i18n::t;
use crate::keys::PlayerKey;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

/// The box's width unless a dialog asks for another.
pub const WIDTH: Pixels = px(440.0);

/// A dialog's view.
pub trait DialogView: Render + EventEmitter<DismissEvent> {
    /// The accessible name (the title).
    fn label(&self, cx: &App) -> SharedString;

    /// What has the focus when the dialog opens (as a rule its first control, the ×; a question: its default answer).
    fn initial_focus(&self, cx: &App) -> FocusHandle;

    /// The × button, Esc (where the settings say so) or a click on the overlay ask the dialog to close: it emits
    /// `DismissEvent` when it does, at once unless the dialog asks first, say.
    fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(DismissEvent);
    }

    /// Whether Esc closes it (with `close_first`); a question only with an answer for Esc.
    fn closes_on_escape(&self, _: &App) -> bool {
        true
    }

    /// Esc with `close_first`, where [`DialogView::closes_on_escape`]: asks to close, unless the dialog has a use of
    /// its own for it (the settings' search field clears its query first).
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(window, cx);
    }

    /// A question (`alert-dialog`): announced as an alert dialog, the overlay does not close it.
    fn alert(&self) -> bool {
        false
    }

    /// A focus that counts as the dialog itself, not as one of its controls: tracked on the dialog's box, it takes a
    /// press there that no control takes. A dialog that listens to keys on its box (or a context on it) needs one: the
    /// host's own focus is outside the box, where they are not heard.
    fn own_focus(&self) -> Option<FocusHandle> {
        None
    }

    /// Whether undo and redo step through the dialog's own draft while it is on top; behind any other dialog they do
    /// nothing.
    fn claims_undo(&self) -> bool {
        false
    }

    /// One step back (or forward, `redo`) in the draft; see [`DialogView::claims_undo`].
    fn undo(&mut self, _redo: bool, _: &mut Window, _: &mut Context<Self>) {}

    /// Whether the dialog has a player that takes its keys while it is on top (the waveform dialog's preview).
    fn has_player(&self) -> bool {
        false
    }

    /// A key of the player; see [`DialogView::has_player`].
    fn player(&mut self, _: PlayerKey, _: &mut Window, _: &mut Context<Self>) {}
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;
/// Undo (`false`) or redo in a dialog's draft.
type Undo = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// A key of a dialog's player.
type Player = Rc<dyn Fn(PlayerKey, &mut Window, &mut App)>;

struct Shown {
    view: AnyView,
    id: EntityId,
    /// The focus trap's container (gpui-base's dialog host).
    container: FocusHandle,
    /// Where the focus was before it opened, given back when it closes.
    previous: Option<FocusHandle>,
    alert: bool,
    label: Rc<dyn Fn(&App) -> SharedString>,
    close: Close,
    /// What Esc does with `close_first`.
    escape: Close,
    escapes: Rc<dyn Fn(&App) -> bool>,
    /// The focus that counts as the dialog itself.
    own_focus: Option<FocusHandle>,
    /// Where the dialog claims undo.
    undo: Option<Undo>,
    /// Where the dialog has a player.
    player: Option<Player>,
    /// When its fade began: at the start of the frame after its first one (see the module documentation).
    opened: Option<Instant>,
    /// When it began to close: it is drawn until its fade is over, but is no longer one of the open dialogs.
    closing: Option<Instant>,
    _dismissed: Subscription,
}

impl Shown {
    /// The focus that is the dialog itself: its own, inside its box where its keys are heard
    /// ([`DialogView::own_focus`]), or else the host's around it.
    fn itself(&self) -> FocusHandle {
        self.own_focus.clone().unwrap_or_else(|| self.container.clone())
    }
}

/// The window's open dialogs, the last one on top. Rendered by the main view (see the module documentation).
#[derive(Default)]
pub struct DialogHost {
    stack: Vec<Shown>,
    /// A strip over the window's whole width that dialogs leave free ([`DialogHost::spare`]).
    spared: Option<Bounds<Pixels>>,
}

/// What popups need to know of the dialogs over them (see the module documentation).
#[derive(Clone, Default)]
struct DialogLayers {
    /// How many dialogs have been opened: a menu closes when it changes.
    opened: u64,
    /// The topmost open dialog's container.
    top: Option<FocusHandle>,
}

impl Global for DialogLayers {}

/// Counts the dialogs opened so far; observe [`DialogLayers`] changes with [`observe_opened`].
pub fn opened(cx: &App) -> u64 {
    cx.try_global::<DialogLayers>().map_or(0, |layers| layers.opened)
}

/// Calls `f` whenever a dialog opens or closes (a menu closes when [`opened`] has changed).
pub fn observe_opened<T: 'static>(
    cx: &mut Context<T>,
    f: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> Subscription {
    cx.observe_global::<DialogLayers>(f)
}

/// Whether a dialog is open (they open in the main window).
pub fn any_open(cx: &App) -> bool {
    cx.try_global::<DialogLayers>().is_some_and(|layers| layers.top.is_some())
}

/// Whether an open dialog lies over the popup or other content `focus` tracks: the topmost dialog does not contain it.
pub fn covers(focus: &FocusHandle, window: &Window, cx: &App) -> bool {
    cx.try_global::<DialogLayers>()
        .and_then(|layers| layers.top.as_ref())
        .is_some_and(|top| !top.contains(focus, window))
}

/// How many times more a dialog is deferred for each one below it, at most: four, so its content's popups (a menu in
/// a popover: three more) and a tooltip in them stay within GPUI's ten depths of nesting, past which it panics. A
/// sixth stacked dialog shares the fifth's depth (a popover open in the fifth would draw over it).
const MAX_NESTING: usize = 4;

/// `element` deferred at `POPUP_PRIORITY`, once and then once more for each of the `layer` dialogs below it (at most
/// [`MAX_NESTING`]), so it is laid out, hit-tested and drawn after all that was deferred inside the dialogs below.
fn nested(element: impl IntoElement, layer: usize) -> AnyElement {
    let mut element = deferred(element).with_priority(POPUP_PRIORITY).into_any_element();
    for _ in 0..layer.min(MAX_NESTING) {
        element = deferred(element).with_priority(POPUP_PRIORITY).into_any_element();
    }
    element
}

impl DialogHost {
    /// Keeps dialogs off `strip`, which goes over the window's whole width: it is neither dimmed nor covered, and takes
    /// clicks while a dialog is open. The dialogs are laid out in the larger part beside it. Called while the strip is
    /// drawn; `None`: there is none.
    pub fn spare(&mut self, strip: Option<Bounds<Pixels>>, window: &Window) {
        if self.spared != strip {
            self.spared = strip;
            // (`notify` does nothing while drawing.)
            window.request_animation_frame();
        }
    }

    /// Opens `view` on top of the open dialogs; the focus moves into it.
    pub fn open<V: DialogView>(&mut self, view: Entity<V>, window: &mut Window, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let initial = view.read(cx).initial_focus(cx);
        let alert = view.read(cx).alert();
        let dismissed = cx.subscribe_in(&view, window, move |host, _, _: &DismissEvent, window, cx| {
            host.close(id, window, cx)
        });
        let close: Close = {
            let view = view.downgrade();
            Rc::new(move |window, cx| {
                let _ = view.update(cx, |view, cx| view.request_close(window, cx));
            })
        };
        let escape: Close = {
            let view = view.downgrade();
            Rc::new(move |window, cx| {
                let _ = view.update(cx, |view, cx| view.escape(window, cx));
            })
        };
        let label = {
            let view = view.downgrade();
            Rc::new(move |cx: &App| view.upgrade().map(|view| view.read(cx).label(cx)).unwrap_or_default())
        };
        let escapes = {
            let view = view.downgrade();
            Rc::new(move |cx: &App| view.upgrade().is_some_and(|view| view.read(cx).closes_on_escape(cx)))
        };
        let undo: Option<Undo> = view.read(cx).claims_undo().then(|| {
            let view = view.downgrade();
            Rc::new(move |redo: bool, window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.undo(redo, window, cx));
            }) as Undo
        });
        let player: Option<Player> = view.read(cx).has_player().then(|| {
            let view = view.downgrade();
            Rc::new(move |key: PlayerKey, window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.player(key, window, cx));
            }) as Player
        });
        let own_focus = view.read(cx).own_focus();
        self.stack.push(Shown {
            view: view.into(),
            id,
            container: cx.focus_handle(),
            previous: None,
            alert,
            label,
            close,
            escape,
            escapes,
            own_focus,
            undo,
            player,
            opened: None,
            closing: None,
            _dismissed: dismissed,
        });
        // Menus close now (they observe this), popovers know they are covered.
        self.publish(true, cx);
        // After what else this event does: a popover it came from gives the focus back when it closes, and so does
        // a menu, once its closing (an effect of the line above) has run, which the second deferral waits for.
        let host = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            window.defer(cx, move |window, cx| {
                let previous = window.focused(cx);
                let _ = host.update(cx, |host, _| {
                    if let Some(shown) = host.stack.iter_mut().find(|shown| shown.id == id) {
                        shown.previous = previous;
                    }
                });
                window.focus(&initial, cx);
            });
        });
        cx.notify();
    }

    /// Tells the popups what lies over them now ([`DialogLayers`]); `opening` counts one more opened dialog.
    fn publish(&self, opening: bool, cx: &mut App) {
        let mut layers = cx.try_global::<DialogLayers>().cloned().unwrap_or_default();
        layers.opened += u64::from(opening);
        layers.top = self.top().map(|top| top.container.clone());
        cx.set_global(layers);
    }

    /// Closes the dialog of `view` and gives the focus back; it fades out (see the module documentation). Under another
    /// open dialog (a question over it) the focus stays where it is, and that dialog gives it back in its stead.
    fn close(&mut self, view: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.stack.iter().position(|shown| shown.id == view && shown.closing.is_none()) else {
            return;
        };
        let previous = if cx.reduce_motion() {
            self.stack.remove(at).previous
        } else {
            self.stack[at].closing = Some(cx.background_executor().now());
            self.stack[at].previous.take()
        };
        let above = self.stack.iter_mut().skip(at).find(|shown| shown.id != view && shown.closing.is_none());
        match (above, previous) {
            (Some(above), previous) => above.previous = previous,
            (None, Some(previous)) => window.focus(&previous, cx),
            (None, None) => {
                if let Some(top) = self.top() {
                    window.focus(&top.itself(), cx);
                }
            }
        }
        self.publish(false, cx);
        cx.notify();
    }

    /// Closes every open dialog of type `V`, without asking it.
    pub fn close_all<V: 'static>(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let of_type = |shown: &&Shown| shown.view.entity_type() == TypeId::of::<V>();
        let ids: Vec<EntityId> = self.open_dialogs().filter(of_type).map(|shown| shown.id).collect();
        for id in ids {
            self.close(id, window, cx);
        }
    }

    /// The open dialogs, the last one on top (not those closing).
    fn open_dialogs(&self) -> impl DoubleEndedIterator<Item = &Shown> {
        self.stack.iter().filter(|shown| shown.closing.is_none())
    }

    /// The topmost open dialog.
    fn top(&self) -> Option<&Shown> {
        self.open_dialogs().next_back()
    }

    pub fn is_open(&self) -> bool {
        self.top().is_some()
    }

    /// Whether a question waits for its answer.
    pub fn asks(&self) -> bool {
        self.open_dialogs().any(|shown| shown.alert)
    }

    /// The open dialog of type `V`, the topmost if several are.
    pub fn find<V: 'static>(&self) -> Option<Entity<V>> {
        self.open_dialogs().rev().find_map(|shown| shown.view.clone().downcast::<V>().ok())
    }

    /// Whether a dialog of type `V` is open.
    pub fn shows<V: 'static>(&self) -> bool {
        self.open_dialogs().any(|shown| shown.view.entity_type() == TypeId::of::<V>())
    }

    /// What Esc does with `close_first`: asks the topmost dialog to close, if Esc closes it.
    pub fn escape(&self, cx: &App) -> Option<impl Fn(&mut Window, &mut App) + use<>> {
        let top = self.top()?;
        (top.escapes)(cx).then(|| {
            let escape = top.escape.clone();
            move |window: &mut Window, cx: &mut App| escape(window, cx)
        })
    }

    /// Undo and redo of the topmost dialog, if it claims them.
    pub fn undo(&self) -> Option<Undo> {
        self.top()?.undo.clone()
    }

    /// The topmost dialog's player, if it has one.
    pub fn player(&self) -> Option<Player> {
        self.top()?.player.clone()
    }

    /// Whether the focus is on a control in the topmost dialog (not on the dialog itself).
    pub fn control_focused(&self, window: &Window, cx: &App) -> bool {
        self.top().is_some_and(|top| {
            top.container.contains_focused(window, cx)
                && !top.container.is_focused(window)
                && !top.own_focus.as_ref().is_some_and(|own| own.is_focused(window))
        })
    }

    /// Where the focus goes when what had it is gone while a dialog is open: the topmost dialog, so Tab stays in it
    /// (its own focus, where its keys are heard, or else the host's around it).
    pub fn fallback_focus(&self) -> Option<FocusHandle> {
        self.top().map(Shown::itself)
    }
}

impl Render for DialogHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = cx.background_executor().now();
        // Those whose closing fade is over are gone.
        self.stack
            .retain(|shown| shown.closing.is_none_or(|closing| reveal::progress(closing, now, cx) < 1.0));
        let mut moving = false;
        for shown in &self.stack {
            match (shown.opened, shown.closing) {
                (_, Some(_)) => moving = true,
                (Some(opened), None) => moving |= reveal::progress(opened, now, cx) < 1.0,
                (None, None) => {
                    let (host, id) = (cx.entity().downgrade(), shown.id);
                    window.on_next_frame(move |_, cx| {
                        let now = cx.background_executor().now();
                        let _ = host.update(cx, |host, cx| {
                            if let Some(shown) =
                                host.stack.iter_mut().find(|shown| shown.id == id && shown.opened.is_none())
                            {
                                shown.opened = Some(now);
                                cx.notify();
                            }
                        });
                    });
                }
            }
        }
        if moving {
            window.request_animation_frame();
        }
        let top = self.top().map(|top| top.id);
        let frame = window_frame(window);
        let parts = beside(self.spared, frame);
        let room = parts.iter().copied().reduce(|most, part| if part.1 > most.1 { part } else { most });
        let (room_top, room_height) = room.unwrap_or((px(0.0), frame.size.height));
        let corners = gpui_kit::component::window_corner_radii(window, cx);
        let dialogs: Vec<_> = self
            .stack
            .iter()
            .enumerate()
            .map(|(i, shown)| {
                let topmost = top == Some(shown.id);
                let close = shown.close.clone();
                let closes = topmost && !shown.alert;
                let key = shown.id.as_u64() as usize;
                let delta = match (shown.opened, shown.closing) {
                    (_, Some(closing)) => 1.0 - reveal::progress(closing, now, cx),
                    _ if cx.reduce_motion() => 1.0,
                    (Some(opened), None) => reveal::progress(opened, now, cx),
                    (None, None) => 0.0,
                };
                // Covers the window: nothing behind it reacts to the pointer; a click on it closes.
                let overlays = parts.clone().into_iter().enumerate().map(move |(part, (top, height))| {
                    let close = close.clone();
                    div()
                        .id(ElementId::Name(format!("dialog-overlay-{key}-{part}").into()))
                        .absolute()
                        .left_0()
                        .top(top)
                        .w_full()
                        .h(height)
                        .when(top == px(0.0), |this| {
                            this.rounded_tl(corners.top_left).rounded_tr(corners.top_right)
                        })
                        .when(top + height >= frame.size.height, |this| {
                            this.rounded_bl(corners.bottom_left).rounded_br(corners.bottom_right)
                        })
                        .occlude()
                        .bg(alpha(0x000000, 0.55))
                        .opacity(delta)
                        .on_any_mouse_down(move |e, window, cx| {
                            cx.stop_propagation();
                            if closes && e.button == MouseButton::Left {
                                close(window, cx);
                            }
                        })
                });
                // Where the box is centred.
                let middle = div()
                    .absolute()
                    .left_0()
                    .top(room_top)
                    .w_full()
                    .h(room_height)
                    .flex()
                    .items_center()
                    .justify_center();
                // The box's shadow is drawn here, to fade in after it (`reveal`). A press on the box stays in it (the
                // overlay behind does not see it); one that no control inside took the focus with (they take it first,
                // bubbling) gives the focus to the dialog itself, so a text field loses it: to its own focus, inside
                // its box where its keys are heard, or else to the host's around it.
                let container = shown.itself();
                let popup = div()
                    .id(("dialog-popup", key))
                    .relative()
                    .flex()
                    .flex_col()
                    .max_h(room_height - space(4.0) * 2.0)
                    .rounded(radius::XL)
                    .occlude()
                    .on_any_mouse_down(move |_, window, cx| {
                        if !window.default_prevented() {
                            window.focus(&container, cx);
                            window.prevent_default();
                        }
                    })
                    .child(shown.view.clone());
                let popup = reveal::zoom_in(popup, reveal::MIDDLE, &shadow_2xl(), delta);
                if shown.closing.is_some() {
                    // On its way out: drawn over what is below it, but no longer a dialog, and taking no input.
                    let shield = div().absolute().inset_0().occlude();
                    return nested(
                        anchored().position(frame.origin).child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(frame.size.width)
                                .h(frame.size.height)
                                .children(overlays)
                                .child(middle.child(popup.child(shield))),
                        ),
                        i,
                    );
                }
                // What gpui-base's `Dialog` host is (role, name, modal while topmost, focus trap), without its key
                // context (the window decides Esc) and its fixed priority (see the module documentation).
                let label = (shown.label)(cx);
                let host = div()
                    .id(("dialog-host", i))
                    .test_support()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(frame.size.width)
                    .h(frame.size.height)
                    .role(if shown.alert { Role::AlertDialog } else { Role::Dialog })
                    .aria_label(label)
                    .when(topmost, |this| {
                        this.a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                    })
                    .track_focus(&shown.container)
                    .focus_trap(format!("dialog-{i}"), &shown.container)
                    .children(overlays)
                    .child(middle.child(popup));
                nested(anchored().position(frame.origin).child(host), i)
            })
            .collect();
        div().children(dialogs)
    }
}

/// The parts of the window (`frame`) above and below `strip`, each by its top in the window and its height; those without
/// any are left out.
fn beside(strip: Option<Bounds<Pixels>>, frame: Bounds<Pixels>) -> Vec<(Pixels, Pixels)> {
    let height = frame.size.height;
    let Some(strip) = strip else { return vec![(px(0.0), height)] };
    let top = (strip.top() - frame.origin.y).clamp(px(0.0), height);
    let bottom = (strip.bottom() - frame.origin.y).clamp(top, height);
    [(px(0.0), top), (bottom, height - bottom)].into_iter().filter(|(_, height)| *height > px(0.0)).collect()
}

/// Where the window is seen, inside its viewport: on Linux a window that draws its own decorations draws a shadow
/// around itself, in a margin of the viewport (the client inset, on the sides it is not tiled at), which a dialog must
/// neither dim nor count as room.
fn window_frame(window: &Window) -> Bounds<Pixels> {
    let paddings = gpui_kit::component::window_paddings(window);
    let viewport = window.viewport_size();
    Bounds {
        origin: point(paddings.left, paddings.top),
        size: size(
            (viewport.width - paddings.left - paddings.right).max(px(0.0)),
            (viewport.height - paddings.top - paddings.bottom).max(px(0.0)),
        ),
    }
}

/// The dialog's box: `width` wide, at most the window less 32 px each way, a column clipped to `radius::XL`, bordered,
/// `card_foreground` in `text::SM` on `card`. A press on it stays in it, and blurs a text field (the host's, around it:
/// the box must not occlude it). Its shadow is the host's, which fades it in after the box.
pub fn dialog_box(id: impl Into<ElementId>, width: Pixels, window: &Window) -> Stateful<Div> {
    let viewport = window_frame(window).size;
    let edge = space(4.0) * 2.0;
    div()
        .id(id)
        .flex()
        .flex_col()
        .w(width.min(viewport.width - edge))
        .max_h(viewport.height - edge)
        .overflow_hidden()
        .rounded(radius::XL)
        .border_1()
        .border_color(rgb(color::BORDER))
        .bg(rgb(color::CARD))
        .text(text::SM)
        .text_color(rgb(color::FOREGROUND))
}

/// A [`dialog_box`] with room for a lot, whatever it holds at the moment: `height` high, at most the window less 32 px.
pub fn tall_dialog_box(
    id: impl Into<ElementId>,
    width: Pixels,
    height: Pixels,
    window: &Window,
) -> Stateful<Div> {
    dialog_box(id, width, window).h(height.min(window.viewport_size().height - space(4.0) * 2.0))
}

/// The width of a question whose footer holds buttons with these labels (semibold: the primary one's): [`WIDTH`],
/// or wider where the buttons need it to stay in one row, as long German labels ("Ohne Speichern beenden",
/// "Speichern und beenden") would wrap the last one to a row of its own. Its text wraps inside that width; a
/// window too narrow for the row still wraps it ([`dialog_box`] keeps the box inside the window).
pub fn fit_buttons<'a>(labels: impl IntoIterator<Item = (&'a str, bool)>, window: &Window) -> Pixels {
    // Each outline or primary button: `space(3)` padding and a 1 px border; `space(2)` between them; the footer's
    // `space(4)` padding; the box's border.
    let (button, gap, footer) = (space(3.0) * 2.0 + px(2.0), space(2.0), space(4.0) * 2.0 + px(2.0));
    let mut needed = footer;
    for (i, (label, semibold)) in labels.into_iter().enumerate() {
        let weight = if semibold { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
        let run = gpui_kit::TextRun {
            len: label.len(),
            font: gpui_kit::Font { weight, ..gpui_kit::font(crate::theme::font::SANS) },
            color: rgb(color::FOREGROUND).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(label.to_owned().into(), text::SM.size, &[run], None);
        // Rounded up, so a fraction of a pixel never wraps the row.
        needed += shaped.width.ceil() + button + if i > 0 { gap } else { px(0.0) };
    }
    WIDTH.max(needed)
}

/// The header: at least `space(12)` high, the title (semibold `text::SM`) at its left, a line under it. Add the
/// [`close_button`] as a child.
pub fn dialog_header(title: impl Into<SharedString>) -> Div {
    dialog_header_with(title.into())
}

/// A [`dialog_header`] whose title is any element (a title with a note beside it).
pub fn dialog_header_with(title: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_none()
        .min_h(space(12.0))
        .items_center()
        .justify_between()
        .gap(space(3.0))
        .border_b_1()
        .border_color(rgb(color::BORDER))
        .px(space(4.0))
        .py(space(3.0))
        .child(div().min_w_0().text(text::SM).font_weight(FontWeight::SEMIBOLD).child(title))
}

/// The × of an edit dialog (a small ghost icon button), named "Close"; `focus` is the dialog's
/// [`DialogView::initial_focus`]. The caller makes a click request the close.
pub fn close_button(focus: &FocusHandle) -> Button {
    ghost("dialog-close", true).with_icon(Icon::X, 19.2, t!("common.close")).track_focus(focus)
}

/// The [`close_button`] of the dialog `V`: it asks the dialog to close.
pub fn closer<V: DialogView>(focus: &FocusHandle, cx: &mut Context<V>) -> Button {
    close_button(focus).on_click(cx.listener(|this, _, window, cx| this.request_close(window, cx)))
}

/// The [`dialog_header`] with the [`closer`].
pub fn closing_header<V: DialogView>(
    title: impl Into<SharedString>,
    focus: &FocusHandle,
    cx: &mut Context<V>,
) -> Div {
    dialog_header(title).child(closer(focus, cx))
}

/// A question's text: 13 px in `fg_2`, `space(4)` around it, its line breaks kept.
pub fn dialog_description(text_: impl Into<SharedString>) -> Div {
    div().p(space(4.0)).text(text::arbitrary(13.0)).text_color(rgb(color::FG_2)).child(text_.into())
}

/// The footer: its buttons at the right, wrapping, a line over it.
pub fn dialog_footer() -> Div {
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .justify_end()
        .gap(space(2.0))
        .border_t_1()
        .border_color(rgb(color::BORDER))
        .px(space(4.0))
        .py(space(3.0))
}

/// The scrolling content between header and footer: as tall as `content`, at most what the box leaves
/// it, scrolling with the hover scrollbar. `bar` picks the view's [`HoverBar`].
pub fn dialog_body<V: 'static>(
    scroll: &ScrollHandle,
    bar: fn(&mut V) -> &mut HoverBar,
    shown: &HoverBar,
    content: impl IntoElement,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    body_around(scroll, bar, shown, div().id("dialog-scroll").child(content), cx)
}

/// A [`dialog_body`] that fills what the box leaves it: `content`'s children share the height left over and scroll
/// only where they need more.
pub fn dialog_body_filled<V: 'static>(
    scroll: &ScrollHandle,
    bar: fn(&mut V) -> &mut HoverBar,
    shown: &HoverBar,
    content: Div,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let area = div().id("dialog-scroll").flex().flex_col().flex_1();
    body_around(scroll, bar, shown, area.child(content.flex().flex_col().flex_grow_1().flex_shrink_0()), cx)
        .flex_1()
}

/// `area` as the scroll area of a dialog's body.
fn body_around<V: 'static>(
    scroll: &ScrollHandle,
    bar: fn(&mut V) -> &mut HoverBar,
    shown: &HoverBar,
    area: Stateful<Div>,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    div()
        .id("dialog-body")
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .flex_shrink(1.0)
        .overflow_hidden()
        .child(smooth_wheel("dialog-wheel", scroll))
        .child(scroll_scope(
            scroll,
            area.min_h_0()
                .flex_shrink(1.0)
                .overflow_y_scroll()
                .restrict_scroll_to_axis()
                .track_scroll(scroll),
        ))
        .children(shown.scrollbar(scroll, Instant::now()))
        .hover_bar(bar, cx)
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt;

    use super::*;
    use gpui_kit::TestSupportExt;

    use crate::widgets::MOTION;

    struct Plain(FocusHandle);

    impl EventEmitter<DismissEvent> for Plain {}

    impl Render for Plain {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().id("plain").test_support().track_focus(&self.0)
        }
    }

    impl DialogView for Plain {
        fn label(&self, _: &App) -> SharedString {
            "Plain".into()
        }

        fn initial_focus(&self, _: &App) -> FocusHandle {
            self.0.clone()
        }

        fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
            cx.emit(DismissEvent);
        }
    }

    struct Main(Entity<DialogHost>);

    impl Render for Main {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    /// The fade starts with the frame after the dialog's first one, so the time its first frame takes to build does
    /// not use it up.
    #[gpui_kit::test]
    fn the_fade_starts_once_the_first_frame_is_drawn(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Main(cx.new(|_| DialogHost::default())));
        let opened = |cx: &mut TestAppContext| {
            window.update(cx, |main, _, cx| main.0.read(cx).stack.first().map(|shown| shown.opened)).unwrap()
        };
        window
            .update(cx, |main, window, cx| {
                let view = cx.new(|cx| Plain(cx.focus_handle()));
                main.0.update(cx, |host, cx| host.open(view, window, cx));
            })
            .unwrap();
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        assert_eq!(opened(cx), Some(None), "drawn once: the fade has not begun");
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .unwrap();
        assert!(matches!(opened(cx), Some(Some(_))), "the next frame starts it");
    }

    /// A field inside the box with a plain area beside it.
    struct Form(FocusHandle);

    impl EventEmitter<DismissEvent> for Form {}

    impl Render for Form {
        fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            dialog_box("form", WIDTH, window)
                .child(div().id("field").test_support().track_focus(&self.0).h(px(20.0)).w_full())
                .child(div().id("text").test_support().h(px(20.0)).w_full())
        }
    }

    impl DialogView for Form {
        fn label(&self, _: &App) -> SharedString {
            "Form".into()
        }

        fn initial_focus(&self, _: &App) -> FocusHandle {
            self.0.clone()
        }

        fn request_close(&mut self, _: &mut Window, cx: &mut Context<Self>) {
            cx.emit(DismissEvent);
        }
    }

    /// A press in the box beside a focused field takes the focus from it to the dialog itself, which stays open.
    #[gpui_kit::test]
    fn a_press_beside_a_field_blurs_it(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Main(cx.new(|_| DialogHost::default())));
        let view = window
            .update(cx, |main, window, cx| {
                let view = cx.new(|cx| Form(cx.focus_handle()));
                main.0.update(cx, |host, cx| host.open(view.clone(), window, cx));
                view
            })
            .unwrap();
        cx.run_until_parked();
        let field = view.read_with(cx, |form, _| form.0.clone());
        let state = |cx: &mut TestAppContext| {
            window
                .update(cx, |main, window, cx| {
                    let host = main.0.read(cx);
                    (field.is_focused(window), host.control_focused(window, cx), host.is_open())
                })
                .unwrap()
        };
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        assert_eq!(state(cx), (true, true, true));
        cx.update_window(window.into(), |_, window, cx| {
            window.click("text", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(state(cx), (false, false, true), "the dialog has the focus, and is still open");
        cx.update_window(window.into(), |_, window, cx| {
            window.click("field", cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(state(cx), (true, true, true), "a press on the field still focuses it");
    }

    /// A dialog that listens to keys on its box, with its own focus there; counts the keys it hears.
    struct Keyed {
        focus: FocusHandle,
        field: FocusHandle,
        heard: usize,
    }

    impl EventEmitter<DismissEvent> for Keyed {}

    impl Render for Keyed {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            dialog_box("keyed", WIDTH, window)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, _: &gpui_kit::KeyDownEvent, _, _| this.heard += 1))
                .child(div().id("field").test_support().track_focus(&self.field).h(px(20.0)).w_full())
                .child(div().id("text").test_support().h(px(20.0)).w_full())
        }
    }

    impl DialogView for Keyed {
        fn label(&self, _: &App) -> SharedString {
            "Keyed".into()
        }

        fn initial_focus(&self, _: &App) -> FocusHandle {
            self.field.clone()
        }

        fn own_focus(&self) -> Option<FocusHandle> {
            Some(self.focus.clone())
        }
    }

    /// A press beside the controls gives the focus to the dialog's own focus, inside its box, so the keys it listens
    /// to there are still heard (the host's focus is outside the box).
    #[gpui_kit::test]
    fn a_press_beside_the_controls_keeps_the_dialogs_keys(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Main(cx.new(|_| DialogHost::default())));
        let view = window
            .update(cx, |main, window, cx| {
                let view =
                    cx.new(|cx| Keyed { focus: cx.focus_handle(), field: cx.focus_handle(), heard: 0 });
                main.0.update(cx, |host, cx| host.open(view.clone(), window, cx));
                view
            })
            .unwrap();
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("text", cx);
            window.render_frame(cx);
        })
        .unwrap();
        let (own, control) = window
            .update(cx, |main, window, cx| {
                (view.read(cx).focus.is_focused(window), main.0.read(cx).control_focused(window, cx))
            })
            .unwrap();
        assert!(own && !control, "the dialog itself has the focus");
        cx.simulate_keystrokes(window.into(), "x");
        assert_eq!(view.read_with(cx, |view, _| view.heard), 1, "and hears the key");
    }

    /// A closed dialog is no longer open at once and gives the focus back, but stays drawn, taking no input, until it
    /// has faded out.
    #[gpui_kit::test]
    fn a_closed_dialog_fades_out(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|_, cx| Main(cx.new(|_| DialogHost::default())));
        let view = window
            .update(cx, |main, window, cx| {
                let view = cx.new(|cx| Plain(cx.focus_handle()));
                main.0.update(cx, |host, cx| host.open(view.clone(), window, cx));
                view
            })
            .unwrap();
        cx.run_until_parked();
        let drawn = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("plain").is_some()
            })
            .unwrap()
        };
        assert!(drawn(cx));
        assert!(
            cx.update_window(window.into(), |_, window, _| window.try_find("dialog-0").is_some()).unwrap()
        );
        view.update(cx, |_, cx| cx.emit(DismissEvent));
        let open =
            |cx: &mut TestAppContext| window.update(cx, |main, _, cx| main.0.read(cx).is_open()).unwrap();
        assert!(!open(cx), "closed at once");
        assert!(drawn(cx), "still fading out");
        assert!(
            cx.update_window(window.into(), |_, window, _| window.try_find("dialog-0").is_none()).unwrap(),
            "no longer announced as a dialog"
        );
        cx.executor().advance_clock(MOTION);
        assert!(!drawn(cx), "gone once faded");
    }

    /// A popover's content: a button that fills it and counts its presses.
    struct Pop {
        focus: FocusHandle,
        presses: Rc<std::cell::Cell<usize>>,
    }

    impl EventEmitter<DismissEvent> for Pop {}

    impl Focusable for Pop {
        fn focus_handle(&self, _: &App) -> FocusHandle {
            self.focus.clone()
        }
    }

    impl Render for Pop {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let presses = self.presses.clone();
            crate::widgets::popover_panel("pop", "Pop", &self.focus, cx).child(
                Button::new("pop-button")
                    .h(px(200.0))
                    .w_full()
                    .on_click(move |_, _, _| presses.set(presses.get() + 1)),
            )
        }
    }

    /// The main view's own popover and menu under the dialog host, as the header's are.
    struct Covered {
        host: Entity<DialogHost>,
        presses: Rc<std::cell::Cell<usize>>,
    }

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            use crate::widgets::{MenuExt, MenuItem, PopoverExt};
            let presses = self.presses.clone();
            let popover = Button::new("pop-trigger").child("Pop").popover(Anchor::TopLeft, move |_, cx| {
                let presses = presses.clone();
                cx.new(|cx| Pop { focus: cx.focus_handle(), presses })
            });
            let menu = Button::new("menu-trigger")
                .child("Menu")
                .menu(Anchor::TopLeft, |menu, _, _| menu.item(MenuItem::new("entry")));
            div()
                .size_full()
                .flex()
                .items_start()
                .gap(px(300.0))
                .child(popover)
                .child(menu)
                .child(self.host.clone())
        }
    }

    use gpui_kit::{Anchor, Focusable};

    fn covered(cx: &mut TestAppContext) -> (gpui_kit::WindowHandle<Covered>, Rc<std::cell::Cell<usize>>) {
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let presses = Rc::new(std::cell::Cell::new(0));
        let window = cx.add_window({
            let presses = presses.clone();
            move |_, cx| Covered { host: cx.new(|_| DialogHost::default()), presses }
        });
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
        (window, presses)
    }

    fn open_plain(window: gpui_kit::WindowHandle<Covered>, cx: &mut TestAppContext) {
        window
            .update(cx, |main, window, cx| {
                let view = cx.new(|cx| Plain(cx.focus_handle()));
                main.host.update(cx, |host, cx| host.open(view, window, cx));
            })
            .unwrap();
        cx.run_until_parked();
    }

    fn frame(
        window: gpui_kit::WindowHandle<Covered>,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut Window, &mut App),
    ) {
        cx.update_window(window.into(), |_, window, cx| {
            f(window, cx);
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// A click outside the window (it is no longer the active one) closes an open popover, as it does a menu.
    #[gpui_kit::test]
    fn leaving_the_window_closes_a_popover_and_a_menu(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let (window, _) = covered(cx);
        for (trigger, content) in [("pop-trigger", "pop-button"), ("menu-trigger", "menu")] {
            cx.update_window(window.into(), |_, window, _| window.activate_window()).unwrap();
            frame(window, cx, |window, cx| window.click(trigger, cx));
            let shown = |cx: &mut TestAppContext| {
                cx.update_window(window.into(), |_, window, cx| {
                    window.render_frame(cx);
                    window.try_find(content).is_some()
                })
                .unwrap()
            };
            assert!(shown(cx), "{trigger} opens");
            gpui_kit::VisualTestContext::from_window(window.into(), cx).deactivate_window();
            cx.executor().advance_clock(super::super::reveal::DURATION);
            frame(window, cx, |_, _| {});
            assert!(!shown(cx), "{trigger} closes");
        }
    }

    /// A dialog opened over an open popover lies over it: the popover stays open, but a press on it reaches the
    /// dialog's overlay (closing the dialog), not the popover, and does not close the popover.
    #[gpui_kit::test]
    fn a_dialog_covers_an_open_popover(cx: &mut TestAppContext) {
        let (window, presses) = covered(cx);
        frame(window, cx, |window, cx| window.click("pop-trigger", cx));
        frame(window, cx, |window, cx| window.click("pop-button", cx));
        assert_eq!(presses.get(), 1, "the popover takes presses while it is on top");
        open_plain(window, cx);
        frame(window, cx, |_, _| {});
        // A press where the popover's button is drawn (the helper's `click` refuses a covered element).
        frame(window, cx, |window, cx| {
            let at = window.find("pop-button").bounds().center();
            window.drag(at, at, cx);
        });
        assert_eq!(presses.get(), 1, "the dialog's overlay took the press");
        let open = window.update(cx, |main, _, cx| main.host.read(cx).is_open()).unwrap();
        assert!(!open, "the press on the overlay closed the dialog");
        frame(window, cx, |window, cx| window.click("pop-button", cx));
        assert_eq!(presses.get(), 2, "the popover is still open and on top again");
    }

    /// A menu does not stay open under a dialog that opens while it is open.
    #[gpui_kit::test]
    fn a_dialog_closes_an_open_menu(cx: &mut TestAppContext) {
        let (window, _) = covered(cx);
        frame(window, cx, |window, cx| window.click("menu-trigger", cx));
        let menu_shown = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, _| window.try_find("menu").is_some()).unwrap()
        };
        assert!(menu_shown(cx));
        open_plain(window, cx);
        frame(window, cx, |_, _| {});
        assert!(!menu_shown(cx), "closed by the dialog");
        let focused = window
            .update(cx, |main, window, cx| main.host.read(cx).stack[0].container.contains_focused(window, cx))
            .unwrap();
        assert!(focused, "the dialog has the focus");
    }

    /// A dialog that closes under another one leaves the focus in that one, which gives it back to where it was before
    /// both.
    #[gpui_kit::test]
    fn a_dialog_closed_under_another_leaves_it_the_focus(cx: &mut TestAppContext) {
        struct Behind(FocusHandle, Entity<DialogHost>);
        impl Render for Behind {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(div().track_focus(&self.0)).child(self.1.clone())
            }
        }
        crate::theme::init_test(cx);
        for reduce_motion in [true, false] {
            cx.update(|cx| cx.set_reduce_motion(reduce_motion));
            let window = cx.add_window(|window, cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                Behind(focus, cx.new(|_| DialogHost::default()))
            });
            let open = |cx: &mut TestAppContext| {
                let view = window
                    .update(cx, |main, window, cx| {
                        let view = cx.new(|cx| Plain(cx.focus_handle()));
                        main.1.update(cx, |host, cx| host.open(view.clone(), window, cx));
                        view
                    })
                    .unwrap();
                cx.run_until_parked();
                cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
                view
            };
            let (lower, upper) = (open(cx), open(cx));
            lower.update(cx, |_, cx| cx.emit(DismissEvent));
            cx.run_until_parked();
            let focused = window.update(cx, |_, window, cx| upper.read(cx).0.is_focused(window)).unwrap();
            assert!(focused, "the one on top keeps it");
            upper.update(cx, |_, cx| cx.emit(DismissEvent));
            cx.run_until_parked();
            let focused = window.update(cx, |main, window, _| main.0.is_focused(window)).unwrap();
            assert!(focused, "back where it was");
        }
    }
}
