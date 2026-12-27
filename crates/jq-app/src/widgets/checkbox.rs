//! The checkbox with its label (13 px, `fg_2`): for ticking entries of a list and what stands in one dialog with them. A
//! setting that is on or off is a `switch_field`.

use gpui_kit::base::Checkbox as BaseCheckbox;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Corners, Div, Edges, ElementId, IntoElement, MouseButton, SharedString, TestSupportExt,
    Window, div, px, rgb,
};

use super::controls::{focus_outline_bordered, focus_visible, scrim};
use super::{icon, layered, reveal_focus};
use crate::assets::Icon;
use crate::theme::{color, radius, space};

/// A checkbox with its label, the whole row one control: a 16 px box bordered in `input` on `background`, checked
/// filled with `primary` and a 12 px check; disabled with the box faded (under a [`scrim`]) to [`DISABLED`](crate::theme::DISABLED) and the
/// label as it is, the not-allowed cursor over both. gpui-base's `Checkbox` gives it role, state, name, focus and
/// Enter.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    label: impl Into<SharedString>,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Check {
    let label: SharedString = label.into();
    checkbox_with(id, checked, disabled, label.clone(), label, on_change)
}

/// A [`checkbox`] whose label is `content` (a cue's number and title), `name` its accessible name.
pub fn checkbox_with(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    name: impl Into<SharedString>,
    content: impl IntoElement,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Check {
    let id: ElementId = id.into();
    let indicator = div()
        .flex()
        .flex_none()
        .size(space(4.0))
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(if checked { color::PRIMARY } else { color::INPUT }))
        .bg(rgb(if checked { color::PRIMARY } else { color::BACKGROUND }))
        .text_color(rgb(color::PRIMARY_FOREGROUND))
        .when(checked, |this| this.child(icon(Icon::Check, px(12.0))))
        .when(disabled, |this| this.child(scrim(Corners::all(radius::SM), Edges::all(px(1.0)))));
    let base = BaseCheckbox::new(id.clone())
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(name.into())
        .on_change(move |state, _, window, cx| {
            on_change(state == gpui_kit::base::CheckboxState::Checked, window, cx);
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .flex()
        .items_center()
        .gap(space(2.0))
        .text_size(px(13.0))
        .line_height(px(13.0 * 20.0 / 14.0))
        .text_color(rgb(color::FG_2))
        .map(|this| if disabled { this.cursor_not_allowed() } else { this.cursor_pointer() });
    Check { id, base, indicator, disabled, content: content.into_any_element() }
}

/// The element of [`checkbox`]: gpui-base's, with a focus handle of its own that scrolls it into view
/// ([`reveal_focus`]), and the focus ring around the box (1 px outside its border).
#[derive(IntoElement)]
pub struct Check {
    id: ElementId,
    base: BaseCheckbox,
    indicator: Div,
    disabled: bool,
    content: AnyElement,
}

impl Styled for Check {
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Check {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(ElementId::from((self.id, "focus")), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let ring = focus_visible(&focus, window, cx);
        let indicator = self.indicator.when(ring, |this| {
            this.child(focus_outline_bordered(radius::SM, 1.0).id("focus-ring").test_support())
        });
        let indicator =
            if self.disabled { layered(indicator).into_any_element() } else { indicator.into_any_element() };
        reveal_focus(&focus, self.base.track_focus(&focus).child(indicator).child(self.content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Checks;

    impl Render for Checks {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            super::super::track_input(window, cx);
            div()
                .p(px(20.0))
                .child(checkbox("box", true, false, "Box", |_, _, _| {}))
                .child(super::super::outline("after", true).child("B"))
        }
    }

    /// Tab brings the checkbox's ring round its box (16 px, 1 px border, the ring 1 px outside it), and only while it
    /// has the focus.
    #[gpui_kit::test]
    fn a_checkbox_shows_its_ring_round_the_box(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| Checks);
            gpui_kit::base::Root::new(view, window, cx)
        });
        let ring = |cx: &mut gpui_kit::TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.within("box").try_find("focus-ring").map(|ring| ring.bounds())
            })
            .unwrap()
        };
        assert_eq!(ring(cx), None);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        let bounds = ring(cx).expect("Tab rings the checkbox");
        assert_eq!(bounds.size, gpui_kit::size(px(22.0), px(22.0)));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        assert_eq!(ring(cx), None, "the focus moved on");
    }
}
