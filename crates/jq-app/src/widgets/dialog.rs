//! Modal dialogs as the web UI draws them (`app/src/lib/components/ui/dialog/*` and `alert-dialog/*`, our modified
//! shadcn ones): a dimmed overlay (`bg-black/55`) over the window and a box in its middle (`max-w-110 rounded-xl
//! border border-border bg-card text-sm shadow-2xl`, at most the window less 2 rem) with a header (title and the ×
//! button, `border-b`), its content and a footer of buttons (`border-t`).
//!
//! Opening, the overlay fades in and the box fades in coming down the last 8 px into place, its shadow after it
//! (`widgets::reveal`, 100 ms on `ease`); closing plays the same backwards, the dialog no longer taking input. The
//! web UI zooms the box from 95 % instead of sliding it (`zoom-in-95`, `zoom-out-95`): GPUI has no transform for
//! elements, only for images and SVGs, so the slide stands in for it, as in gpui-component's own dialog.
//!
//! The opening's clock starts once the dialog's first frame is drawn, not with GPUI's `with_animation`: that one
//! starts before the dialog's view renders, and a large dialog's first frame (the settings) can take the whole
//! 100 ms, so the dialog would appear at once. Both clocks are the executor's, which tests advance.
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

use super::scroll_scope;
use std::any::TypeId;
use std::rc::Rc;
use std::time::Instant;

use super::Button;
use gpui_kit::base::{AlertDialog, Dialog, Placement};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Context, DismissEvent, Div, ElementId, Entity, EntityId, EventEmitter, FocusHandle,
    FontWeight, MouseButton, Pixels, Render, ScrollHandle, SharedString, Stateful, Subscription, Window,
    anchored, deferred, div, point, px, rgb,
};

use super::menu::shadow_2xl;
use super::{HoverBar, ghost, icon, reveal, smooth_wheel};
use crate::assets::Icon;
use crate::i18n::t;
use crate::theme::{StyleExt, alpha, color, radius, space, text};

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
    /// When its fade began: at the start of the frame after its first one (see the module documentation).
    opened: Option<Instant>,
    /// When it began to close: it is drawn until its fade is over, but is no longer one of the open dialogs.
    closing: Option<Instant>,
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
            opened: None,
            closing: None,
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

    /// Closes the dialog of `view` and gives the focus back; it fades out (see the module documentation).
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
        match previous {
            Some(previous) => window.focus(&previous, cx),
            None => {
                if let Some(top) = self.top() {
                    window.focus(&top.container, cx);
                }
            }
        }
        cx.notify();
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

    /// Whether a dialog of type `V` is open.
    /// The open dialog of type `V`, the topmost if several are.
    pub fn find<V: 'static>(&self) -> Option<Entity<V>> {
        self.open_dialogs().rev().find_map(|shown| shown.view.clone().downcast::<V>().ok())
    }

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

    /// The topmost dialog's player, if it takes Space.
    pub fn space(&self) -> Option<Close> {
        self.top()?.space.clone()
    }

    /// Whether the focus is on a control in the topmost dialog (not on the dialog itself).
    pub fn control_focused(&self, window: &Window, cx: &App) -> bool {
        self.top().is_some_and(|top| {
            top.container.contains_focused(window, cx)
                && !top.container.is_focused(window)
                && !top.own_focus.as_ref().is_some_and(|own| own.is_focused(window))
        })
    }

    /// Where the focus goes when what had it is gone while a dialog is open: the topmost dialog, so Tab stays in it.
    pub fn fallback_focus(&self) -> Option<FocusHandle> {
        self.top().map(|top| top.container.clone())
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
        let viewport = window.viewport_size();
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
                // Covers the window: nothing behind it reacts to the pointer; a click on it closes (`onInteractOutside`).
                let overlay = div()
                    .id(("dialog-overlay", key))
                    .absolute()
                    .size_full()
                    .occlude()
                    .bg(alpha(0x000000, 0.55))
                    .opacity(delta)
                    .on_any_mouse_down(move |e, window, cx| {
                        cx.stop_propagation();
                        if closes && e.button == MouseButton::Left {
                            close(window, cx);
                        }
                    });
                // The box's shadow is drawn here, to fade in after it (`reveal`). A press on the box stays in it (the
                // overlay behind does not see it); one that no control inside took the focus with (they take it
                // first, bubbling) gives the focus to the dialog itself, so a text field loses it as on the web.
                let container = shown.container.clone();
                let popup = div()
                    .id(("dialog-popup", key))
                    .relative()
                    .rounded(radius::XL)
                    .occlude()
                    .on_any_mouse_down(move |_, window, cx| {
                        if !window.default_prevented() {
                            window.focus(&container, cx);
                            window.prevent_default();
                        }
                    })
                    .child(shown.view.clone());
                let popup = reveal::reveal(popup, Placement::Bottom, &shadow_2xl(), delta);
                if shown.closing.is_some() {
                    // On its way out: drawn over what is below it, but no longer a dialog, and taking no input.
                    let shield = div().absolute().inset_0().occlude();
                    return deferred(
                        anchored().position(point(px(0.0), px(0.0))).child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .w(viewport.width)
                                .h(viewport.height)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(overlay)
                                .child(popup.child(shield)),
                        ),
                    )
                    .with_priority(10 + i)
                    .into_any_element();
                }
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
/// overflow-hidden rounded-xl border border-border bg-card text-sm text-card-foreground`, `width` wide (its `max-w-*`).
/// A press on it stays in it, and blurs a text field (the host's, around it: the box must not occlude it). Its
/// `shadow-2xl` is the host's, which fades it in after the box.
pub fn dialog_box(id: impl Into<ElementId>, width: Pixels, window: &Window) -> Stateful<Div> {
    let viewport = window.viewport_size();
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

/// The width of a question whose footer holds buttons with these labels (semibold: the primary one's): [`WIDTH`],
/// or wider where the buttons need it to stay in one row, as long German labels ("Ohne Speichern beenden",
/// "Speichern und beenden") would wrap the last one to a row of its own. Its text wraps inside that width; a
/// window too narrow for the row still wraps it ([`dialog_box`] keeps the box inside the window).
pub fn fit_buttons<'a>(labels: impl IntoIterator<Item = (&'a str, bool)>, window: &Window) -> Pixels {
    // Each outline or primary button: `px-3` and a 1 px border; `gap-2` between them; the footer's `px-4`; the box's
    // border.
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
pub fn close_button(focus: &FocusHandle) -> Button {
    ghost("dialog-close", true)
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
        .child(scroll_scope(
            scroll,
            div()
                .id("dialog-scroll")
                .min_h_0()
                .flex_shrink(1.0)
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(content),
        ))
        .children(shown.scrollbar(scroll, Instant::now()))
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| bar(this).hover(*hovered, cx)))
        .capture_any_mouse_down(cx.listener(move |this, _, _, cx| bar(this).press(true, cx)))
        .capture_any_mouse_up(cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
        .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, _, cx| bar(this).press(false, cx)))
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
}
