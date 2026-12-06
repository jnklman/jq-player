//! Modal dialogs as the web UI draws them (`app/src/lib/components/ui/dialog/*` and `alert-dialog/*`, our modified
//! shadcn ones): a dimmed overlay (`bg-black/55`) over the window and a box in its middle (`max-w-110 rounded-xl
//! border border-border bg-card text-sm shadow-2xl`, at most the window less 2 rem) with a header (title and the ×
//! button, `border-b`), its content and a footer of buttons (`border-t`), both fading in over 100 ms.
//!
//! How to use one:
//!
//! - A dialog is a view implementing [`DialogView`] (and `EventEmitter<DismissEvent>`): its accessible name, the
//!   element the focus starts on, what a request to close does (×, Esc where the settings say so, a click on the
//!   overlay; an edit dialog asks about unsaved changes first) and whether it is a question (`alert-dialog`: no ×,
//!   no closing by the overlay).
//! - It renders its box with [`dialog_box`] and the parts [`dialog_header`] (with [`close_button`]),
//!   [`dialog_body`] (a scrolling area with the hover scrollbar), [`dialog_description`] and [`dialog_footer`].
//! - It is opened with [`DialogHost::open`] on the window's host (`crate::dialogs::open` for the app's dialogs) and
//!   closes itself by emitting `DismissEvent`; the host then gives the focus back to where it was.
//!
//! The host is a child of the main view, so its dialogs are inside the main view's dispatch path: the window's
//! global keys (`main.rs`, `keys.rs`) still see every key, and GO and panic keep working while a dialog is open, as
//! the web UI's `KeyboardScope` keeps them. Esc follows `dialogEscape()`: with `settings.escape = "close_first"` the
//! window asks the topmost dialog to close ([`DialogHost::escape`]), otherwise Esc stays a panic and the dialog
//! stays open; a question closes on Esc only when it names an answer for it.
//!
//! Built on gpui-base's unstyled `Dialog` / `AlertDialog` (role, modal flag, name, focus trap: Tab and Shift-Tab stay
//! inside, layering), drawn here. gpui-component's styled `Dialog` is not used: it opens only in Root's own dialog
//! layer, outside the main view (the window's keys would not see GO while it has the focus), lays out title,
//! content and footer with its own paddings and gaps instead of shadcn's bordered header and footer, sits at a
//! tenth of the window's height instead of its middle, and names its × "Close" in English.

use std::any::TypeId;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::{AlertDialog, Dialog};
use gpui_kit::component::button::Button;
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt, AnyView, App, Context, DismissEvent, Div, ElementId, Entity, EntityId,
    EventEmitter, FocusHandle, FontWeight, MouseButton, Pixels, Render, ScrollHandle, SharedString, Stateful,
    Subscription, Window, div, px, rgb,
};

use super::menu::shadow_2xl;
use super::{HoverBar, ghost, icon, smooth_wheel};
use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

/// The fade of the overlay and the box (`duration-100`).
const FADE: Duration = Duration::from_millis(100);
/// `max-w-110`, the box's width unless a dialog asks for another.
pub const WIDTH: Pixels = px(440.0);

/// A dialog's view.
pub trait DialogView: Render + EventEmitter<DismissEvent> {
    /// The accessible name (the title).
    fn label(&self, cx: &App) -> SharedString;

    /// What has the focus when the dialog opens (bits-ui: its first control, the ×; a question: its default answer).
    fn initial_focus(&self, cx: &App) -> FocusHandle;

    /// The × button, Esc (where the settings say so) or a click on the overlay ask the dialog to close: it emits
    /// `DismissEvent` when it does (after asking, say).
    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>);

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

    /// A focus that counts as the dialog itself, not as one of its controls (a dialog that takes the focus first,
    /// `focusDialog`).
    fn own_focus(&self) -> Option<FocusHandle> {
        None
    }

    /// Whether undo and redo step through the dialog's own draft while it is on top (`claimUndo`); behind any other
    /// dialog they do nothing.
    fn claims_undo(&self) -> bool {
        false
    }

    /// One step back (or forward, `redo`) in the draft; see [`DialogView::claims_undo`].
    fn undo(&mut self, _redo: bool, _: &mut Window, _: &mut Context<Self>) {}

    /// Whether Space goes to the dialog's player while it is on top (the waveform dialog's preview).
    fn takes_space(&self) -> bool {
        false
    }

    /// Space, for the player; see [`DialogView::takes_space`].
    fn space(&mut self, _: &mut Window, _: &mut Context<Self>) {}
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;
/// Undo (`false`) or redo in a dialog's draft.
type Undo = Rc<dyn Fn(bool, &mut Window, &mut App)>;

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
    /// Where the dialog takes Space.
    space: Option<Close>,
    _dismissed: Subscription,
}

/// The window's open dialogs, the last one on top. Rendered by the main view (see the module documentation).
#[derive(Default)]
pub struct DialogHost {
    stack: Vec<Shown>,
}

impl DialogHost {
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
        let space: Option<Close> = view.read(cx).takes_space().then(|| {
            let view = view.downgrade();
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |view, cx| view.space(window, cx));
            }) as Close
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
            space,
            _dismissed: dismissed,
        });
        // After what else this event does (a popover it came from gives the focus back when it closes).
        let host = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let previous = window.focused(cx);
            let _ = host.update(cx, |host, _| {
                if let Some(shown) = host.stack.iter_mut().find(|shown| shown.id == id) {
                    shown.previous = previous;
                }
            });
            window.focus(&initial, cx);
        });
        cx.notify();
    }

    /// Takes the dialog of `view` away and gives the focus back.
    fn close(&mut self, view: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.stack.iter().position(|shown| shown.id == view) else {
            return;
        };
        let shown = self.stack.remove(at);
        match shown.previous {
            Some(previous) => window.focus(&previous, cx),
            None => {
                if let Some(top) = self.stack.last() {
                    window.focus(&top.container, cx);
                }
            }
        }
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        !self.stack.is_empty()
    }

    /// Whether a dialog of type `V` is open.
    pub fn shows<V: 'static>(&self) -> bool {
        self.stack.iter().any(|shown| shown.view.entity_type() == TypeId::of::<V>())
    }

    /// What Esc does with `close_first`: asks the topmost dialog to close, if Esc closes it.
    pub fn escape(&self, cx: &App) -> Option<impl Fn(&mut Window, &mut App) + use<>> {
        let top = self.stack.last()?;
        (top.escapes)(cx).then(|| {
            let escape = top.escape.clone();
            move |window: &mut Window, cx: &mut App| escape(window, cx)
        })
    }

    /// Undo and redo of the topmost dialog, if it claims them.
    pub fn undo(&self) -> Option<Undo> {
        self.stack.last()?.undo.clone()
    }

    /// The topmost dialog's player, if it takes Space.
    pub fn space(&self) -> Option<Close> {
        self.stack.last()?.space.clone()
    }

    /// Whether the focus is on a control in the topmost dialog (not on the dialog itself).
    pub fn control_focused(&self, window: &Window, cx: &App) -> bool {
        self.stack.last().is_some_and(|top| {
            top.container.contains_focused(window, cx)
                && !top.container.is_focused(window)
                && !top.own_focus.as_ref().is_some_and(|own| own.is_focused(window))
        })
    }

    /// Where the focus goes when what had it is gone while a dialog is open: the topmost dialog, so Tab stays in it.
    pub fn fallback_focus(&self) -> Option<FocusHandle> {
        self.stack.last().map(|top| top.container.clone())
    }
}

impl Render for DialogHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.stack.len();
        let dialogs: Vec<_> = self
            .stack
            .iter()
            .enumerate()
            .map(|(i, shown)| {
                let topmost = i + 1 == count;
                let close = shown.close.clone();
                let closes = topmost && !shown.alert;
                let key = shown.id.as_u64() as usize;
                // Covers the window: nothing behind it reacts to the pointer; a click on it closes (`onInteractOutside`).
                let overlay = div()
                    .id(("dialog-overlay", key))
                    .absolute()
                    .size_full()
                    .occlude()
                    .bg(alpha(0x000000, 0.55))
                    .on_any_mouse_down(move |e, window, cx| {
                        cx.stop_propagation();
                        if closes && e.button == MouseButton::Left {
                            close(window, cx);
                        }
                    })
                    .with_animation(("dialog-overlay-fade", key), Animation::new(FADE), |this, delta| {
                        this.opacity(delta)
                    });
                let popup = div().child(shown.view.clone()).with_animation(
                    ("dialog-fade", key),
                    Animation::new(FADE),
                    |this, delta| this.opacity(delta),
                );
                let label = (shown.label)(cx);
                if shown.alert {
                    AlertDialog::new(cx)
                        .layer(i, topmost)
                        .focus_handle(shown.container.clone())
                        .accessibility_label(label)
                        .close_on_escape(false)
                        .on_cancel(|_, _, _| false)
                        .backdrop(overlay)
                        .popup(popup)
                        .into_any_element()
                } else {
                    Dialog::new(cx)
                        .layer(i, topmost)
                        .focus_handle(shown.container.clone())
                        .accessibility_label(label)
                        .close_on_escape(false)
                        .close_on_backdrop_press(false)
                        .on_cancel(|_, _, _| false)
                        .backdrop(overlay)
                        .popup(popup)
                        .into_any_element()
                }
            })
            .collect();
        div().children(dialogs)
    }
}

/// The dialog's box (`dialog-content.svelte`): `w-[calc(100%-2rem)] max-w-110 max-h-[calc(100%-2rem)] flex flex-col
/// overflow-hidden rounded-xl border border-border bg-card text-sm text-card-foreground shadow-2xl`, `width` wide
/// (its `max-w-*`). A press on it stays in it.
pub fn dialog_box(id: impl Into<ElementId>, width: Pixels, window: &Window) -> Stateful<Div> {
    let viewport = window.viewport_size();
    let edge = space(4.0) * 2.0;
    div()
        .id(id)
        .occlude()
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
        .shadow(shadow_2xl())
}

/// The header (`dialog-header.svelte`, with `dialog-title.svelte` in it): `flex min-h-12 shrink-0 items-center
/// justify-between gap-3 border-b border-border px-4 py-3`, the title `text-sm font-semibold`. Add the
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

/// The × of an edit dialog (`EditDialog.svelte`'s `Dialog.Close`: ghost, `icon-sm`, `size-7 rounded-md text-base`),
/// named "Close"; `focus` is the dialog's [`DialogView::initial_focus`]. The caller makes a click request the close.
pub fn close_button(focus: &FocusHandle, cx: &App) -> Button {
    ghost("dialog-close", true, cx)
        .track_focus(focus)
        .size(space(7.0))
        .flex_none()
        .rounded(radius::MD)
        .accessibility_label(t!("common.close"))
        .child(div().flex().child(icon(Icon::X, px(19.2))))
}

/// A question's text (`alert-dialog-description.svelte`): `m-0 p-4 text-[13px] text-fg-2`, its line breaks kept.
pub fn dialog_description(text_: impl Into<SharedString>) -> Div {
    div().p(space(4.0)).text(text::arbitrary(13.0)).text_color(rgb(color::FG_2)).child(text_.into())
}

/// The footer (`dialog-footer.svelte`): `flex shrink-0 flex-wrap justify-end gap-2 border-t border-border px-4 py-3`.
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

/// The scrolling content between header and footer (`ScrollArea`): as tall as `content`, at most what the box leaves
/// it, scrolling with the hover scrollbar. `bar` picks the view's [`HoverBar`].
pub fn dialog_body<V: 'static>(
    scroll: &ScrollHandle,
    bar: fn(&mut V) -> &mut HoverBar,
    shown: &HoverBar,
    content: impl IntoElement,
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
        .child(
            div()
                .id("dialog-scroll")
                .min_h_0()
                .flex_shrink(1.0)
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        )
        .children(shown.scrollbar(scroll, Instant::now()))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| bar(this).hover(*hovered, cx)))
        .capture_any_mouse_down(cx.listener(move |this, _, _, cx| bar(this).press(true, cx)))
        .capture_any_mouse_up(cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
}
