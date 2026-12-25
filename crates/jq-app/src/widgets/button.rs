//! The app's button (the helpers in `controls` give it its looks): gpui-base's unstyled `Button` (role, name, focus and
//! Tab stop, Enter/Space, disabled state) drawn as gpui-component's styled `Button` draws a custom variant
//! ([`Colors`]), with the app's focus ring.
//!
//! Every button has the app's one focus ring (2 px `ring`, 1 px outside the border box, following the corners), shown
//! after keyboard input and kept while the pointer moves, until the next press ([`focus_visible`]). gpui-component's
//! `Button` draws a ring of its own look (a 3 px band at 50 % or a 1 px line), since 0.13 only while GPUI's
//! `last_input_was_keyboard()`, which any mouse move ends; and it puts the caller's children into a clipping box of its
//! own, so a ring among them is cut off at the padding. So the button is built here: the root as gpui-component's
//! (`space(8)` high, `space(2.5)` padding, the theme's radius, line height 1.25, the colours of each state), the same
//! content box (`text::SM`, a `space(2)` gap, centred, clipping), and the focus ring beside it on the root, round the
//! corners and outside the border the button ends up with, painted after everything else in the layer it is in
//! ([`ring`]) so that a button after it (in a group) does not cover it.
//!
//! The caller's style refines the root over those defaults, also while selected or disabled; hover and press colours
//! win over it, as in gpui-component. Only its overflow is dropped: the root never clips (the content box does), or
//! the ring would be cut off.
//!
//! Disabled, the button keeps its resting look and fades as a whole to [`DISABLED`] (one with a fill of its own under
//! a [`scrim`](super::controls::scrim), so the fill does not shine through its text), with the not-allowed cursor over
//! whatever cursor the caller gave, no hover, no press and no tooltip; a button that shows a field's value (a select's
//! trigger, [`Button::field`]) keeps its strength instead. The callers set no disabled look of their own.

use std::rc::Rc;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::{ActiveTheme, Colorize, Disableable, GlobalState, Selectable};
use gpui_kit::prelude::*;
use gpui_kit::{
    AbsoluteLength, AnyElement, App, ClickEvent, Corners, Div, Edges, ElementId, FocusHandle, Hsla,
    Interactivity, MouseButton, Pixels, Refineable, Role, SharedString, StyleRefinement, TestSupportExt,
    Window, accesskit, div, px, relative, rgb,
};

use super::controls::{focus_visible, ring_corners, ring_frame};
use super::{icon, layered, outline_content, reveal_focus, ring};
use crate::assets::Icon;
use crate::theme::{DISABLED, StyleExt, radius, space, text};

type HoverHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

/// A button's colours, as gpui-component's `ButtonCustomVariant` takes them: `color` is the border (and the fill at
/// rest, at 20 %, unless the style sets one), `foreground` the text, `hover` and `active` the fill under the pointer
/// and while pressed or selected, `hover_foreground` the text under the pointer.
#[derive(Clone, Copy, Default)]
pub struct Colors {
    color: Option<Hsla>,
    foreground: Option<Hsla>,
    hover_foreground: Option<Hsla>,
    hover: Option<Hsla>,
    active: Option<Hsla>,
}

impl Colors {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }

    pub fn foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    pub fn hover_foreground(mut self, color: Hsla) -> Self {
        self.hover_foreground = Some(color);
        self
    }

    pub fn hover(mut self, color: Hsla) -> Self {
        self.hover = Some(color);
        self
    }

    pub fn active(mut self, color: Hsla) -> Self {
        self.active = Some(color);
        self
    }
}

/// See the module documentation.
#[derive(IntoElement)]
pub struct Button {
    base: BaseButton,
    id: ElementId,
    /// The focus handle the caller gave ([`Button::track_focus`]); otherwise the one the button keeps itself.
    focus: Option<FocusHandle>,
    /// The corner radius; the theme's (`radius::LG`) unless given.
    rounded: Option<Pixels>,
    colors: Colors,
    children: Vec<AnyElement>,
    disabled: bool,
    /// Disabled, it reads as a field (see [`Button::field`]).
    field: bool,
    selected: bool,
    /// The menu or popover it opens is open: drawn as selected.
    open: bool,
    toggled: Option<bool>,
    /// An option of a list box, and whether it is the selected one (for accessibility only).
    option: Option<bool>,
    /// Where the focus ring lies from the border box: 1 px outside unless given.
    ring_offset: f32,
    on_hover: Option<HoverHandler>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let id = id.into();
        Self {
            base: BaseButton::new(id.clone()),
            id,
            focus: None,
            rounded: None,
            colors: Colors::default(),
            children: Vec::new(),
            disabled: false,
            field: false,
            selected: false,
            open: false,
            toggled: None,
            option: None,
            ring_offset: 1.0,
            on_hover: None,
        }
    }

    /// The corner radius on all corners (`rounded_l` and the like refine single ones over it).
    pub fn rounded(mut self, radius: Pixels) -> Self {
        self.rounded = Some(radius);
        self
    }

    /// A button that shows a field's value (a select's trigger): disabled, it is not faded but keeps its box and turns
    /// its text `fg_2`, as a disabled text input does.
    pub fn field(mut self) -> Self {
        self.field = true;
        self
    }

    pub fn custom(mut self, colors: Colors) -> Self {
        self.colors = colors;
        self
    }

    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
        self
    }

    /// A toggle's state, for accessibility only.
    pub fn toggled(mut self, toggled: bool) -> Self {
        self.toggled = Some(toggled);
        self
    }

    /// Announced as an option of a list box, `selected` or not; its look is the caller's.
    pub fn option(mut self, selected: bool) -> Self {
        self.option = Some(selected);
        self
    }

    /// The focus ring `offset` px outside the border box, inside where negative (−2: rows of a list, where the next row
    /// and the list's clipping would cover a ring outside).
    pub fn ring_offset(mut self, offset: f32) -> Self {
        self.ring_offset = offset;
        self
    }

    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.base = self.base.on_click(handler);
        self
    }

    /// The pointer entered or left; not while disabled (so a disabled button shows no tooltip).
    pub fn on_hover(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Rc::new(handler));
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.base = self.base.tab_stop(tab_stop);
        self
    }

    /// A button of ordinary size that says `label`, which is its accessible name too: at least `space(8)` high with
    /// `space(3)` padding, 13 px text.
    pub fn labelled(self, label: impl Into<SharedString>) -> Self {
        self.labelled_content(label.into(), |label| outline_content().child(label))
    }

    /// A [`Button::labelled`] button with `glyph` before its text.
    pub fn labelled_with(self, glyph: impl IntoElement, label: impl Into<SharedString>) -> Self {
        self.labelled_content(label.into(), |label| outline_content().child(glyph).child(label))
    }

    fn labelled_content(self, label: SharedString, content: impl FnOnce(SharedString) -> Div) -> Self {
        self.min_h(space(8.0)).px(space(3.0)).accessibility_label(label.clone()).child(content(label))
    }

    /// The small button that says `label`, which is its accessible name too: at least `space(7)` high with `space(2.5)`
    /// padding, `text::XS`.
    pub fn small(self, label: impl Into<SharedString>) -> Self {
        self.small_content(label.into(), |label| outline_content().child(label))
    }

    /// A [`Button::small`] button with `glyph`, `size` px large, before its text.
    pub fn small_with(self, glyph: Icon, size: f32, label: impl Into<SharedString>) -> Self {
        self.small_content(label.into(), |label| {
            outline_content().gap(space(1.0)).child(icon(glyph, px(size))).child(label)
        })
    }

    fn small_content(self, label: SharedString, content: impl FnOnce(SharedString) -> Div) -> Self {
        self.min_h(space(7.0))
            .px(space(2.5))
            .rounded(radius::MD)
            .accessibility_label(label.clone())
            .child(content(label).text(text::XS))
    }

    /// The square button of 28 px with only `glyph`, `size` px large, named `label`.
    pub fn with_icon(self, glyph: Icon, size: f32, label: impl Into<SharedString>) -> Self {
        self.square(space(7.0), glyph, size, label.into())
    }

    /// The square button of 24 px with only `glyph`, 1.2 em of `text::SM`, named `label`.
    pub fn with_small_icon(self, glyph: Icon, label: impl Into<SharedString>) -> Self {
        self.square(space(6.0), glyph, 14.0 * 1.2, label.into())
    }

    fn square(self, side: Pixels, glyph: Icon, size: f32, label: SharedString) -> Self {
        self.size(side)
            .flex_none()
            .rounded(radius::MD)
            .accessibility_label(label)
            .child(div().flex().child(icon(glyph, px(size))))
    }
}

/// The corners and border widths of a style whose radii and borders are all set (in pixels).
fn frame(style: &StyleRefinement, rem: Pixels) -> (Corners<Pixels>, Edges<Pixels>) {
    let length = |length: Option<AbsoluteLength>| length.map_or(Pixels::ZERO, |length| length.to_pixels(rem));
    let (radii, widths) = (&style.corner_radii, &style.border_widths);
    let corners = Corners {
        top_left: length(radii.top_left),
        top_right: length(radii.top_right),
        bottom_right: length(radii.bottom_right),
        bottom_left: length(radii.bottom_left),
    };
    let border = Edges {
        top: length(widths.top),
        right: length(widths.right),
        bottom: length(widths.bottom),
        left: length(widths.left),
    };
    (corners, border)
}

impl RenderOnce for Button {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // The same keyed state gpui-base's `Button` keeps its handle in when it is given none.
        let focus = self.focus.clone().unwrap_or_else(|| {
            window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone()
        });
        let (disabled, selected) = (self.disabled, self.selected || self.open);
        let theme = cx.theme();
        let transparent = theme.transparent;
        let colors = self.colors;
        let color = colors.color.unwrap_or(transparent);
        let foreground = colors.foreground.unwrap_or(theme.foreground);
        let hover = colors.hover.unwrap_or(transparent);
        let active = colors.active.unwrap_or(transparent);
        let hover_foreground = colors.hover_foreground.unwrap_or(foreground);
        let (fill, border, text) = if selected {
            (active, color, foreground)
        } else {
            (color.mix_oklab(transparent, 0.2), color, foreground)
        };
        let radius = self.rounded.unwrap_or(theme.radius);

        // gpui-component's root under the caller's style.
        let caller = std::mem::take(self.base.style());
        let mut base = self
            .base
            .cursor_default()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .h_8()
            .px_2p5()
            .rounded(radius)
            .line_height(relative(1.25))
            .bg(fill)
            .border_color(border)
            .text_color(text);
        base.style().refine(&caller);
        // The content box clips; a clipping root would cut off the ring outside the border.
        base.style().overflow = Default::default();
        let rem = window.rem_size();
        let (corners, edges) = frame(base.style(), rem);
        // Disabled: a field's text in `fg-2`; a filled button under the scrim (its text and icons lie on the fill),
        // one on no fill of its own faded.
        let mut scrim = false;
        if disabled {
            base = base.cursor_not_allowed();
            let fill =
                base.style().background.as_ref().and_then(|fill| fill.color()).and_then(|bg| bg.as_solid());
            if self.field {
                base = base.text_color(rgb(crate::theme::color::FG_2));
            } else if fill.is_some_and(|fill| fill.is_opaque()) {
                scrim = true;
            } else {
                base = base.opacity(DISABLED);
            }
        }
        let ring = focus_visible(&focus, window, cx).then(|| {
            let frame = ring_frame(edges, self.ring_offset).id("focus-ring").test_support();
            ring(frame, ring_corners(corners, self.ring_offset))
        });

        let content = div()
            .id("label")
            .flex()
            .flex_row()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .items_center()
            .justify_center()
            .text_sm()
            .gap_2()
            .children(self.children);
        let on_hover = self.on_hover.filter(|_| !disabled);
        let button = base
            .track_focus(&focus)
            .disabled(disabled)
            .selected(selected)
            .when(!disabled && !selected, |this| {
                this.hover(|style| style.bg(hover).border_color(color).text_color(hover_foreground))
                    .active(|style| style.bg(active).border_color(color).text_color(foreground))
            })
            .when(!disabled, |this| {
                this.on_any_mouse_down(|event, window, cx| {
                    // A press with any mouse button does not focus the button, nor start a text selection.
                    window.prevent_default();
                    if event.button == MouseButton::Left {
                        GlobalState::suppress_text_selection(cx);
                    }
                })
            })
            .when_some(on_hover, |this, on_hover| {
                this.on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
            })
            .when_some(self.toggled, |this, toggled| {
                this.aria_toggled(if toggled { accesskit::Toggled::True } else { accesskit::Toggled::False })
            })
            .when_some(self.option, |this, selected| this.role(Role::ListBoxOption).aria_selected(selected))
            .child(content)
            .children(scrim.then(|| super::controls::scrim(corners, edges)))
            .when_some(ring, |this, ring| this.child(ring));
        let button = reveal_focus(&focus, button);
        // Under the scrim in a layer, for the scrim to cover the border.
        if scrim { layered(button).into_any_element() } else { button.into_any_element() }
    }
}

impl Styled for Button {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl ParentElement for Button {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements)
    }
}

impl InteractiveElement for Button {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.base.interactivity()
    }
}

impl Disableable for Button {
    fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Selectable for Button {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }

    fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    fn is_open(&self) -> bool {
        self.open
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{Context, Entity, TestAppContext, div, px};

    use super::*;
    use crate::widgets::{outline, pointer_pressed, track_input};

    struct Two;

    impl Render for Two {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            // As the main view does.
            track_input(window, cx);
            div()
                .id("spot")
                .test_support()
                .flex()
                .gap(px(20.0))
                .p(px(20.0))
                .capture_any_mouse_down(|_, window, cx| pointer_pressed(window, cx))
                .child(outline("first", true).child("A"))
                .child(outline("second", true).child("B"))
                .child(outline("inset", true).ring_offset(-2.0).child("C"))
        }
    }

    /// Tab brings the focus ring (2 px, 1 px outside the border box), a moving pointer keeps it, a press takes it away.
    #[gpui_kit::test]
    fn a_button_keeps_its_ring_until_a_press(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let view: Entity<Two> = cx.new(|_| Two);
            Root::new(view, window, cx)
        });
        let rings = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                ["first", "second"].map(|id| window.within(id).try_find("focus-ring").is_some())
            })
            .unwrap()
        };
        assert_eq!(rings(cx), [false, false]);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.press("tab", cx);
        })
        .unwrap();
        assert_eq!(rings(cx), [true, false], "Tab");
        cx.update_window(window.into(), |_, window, cx| {
            let button = window.find("first").bounds();
            let ring = window.within("first").find("focus-ring").bounds();
            assert_eq!(ring.origin, button.origin - gpui_kit::point(px(3.0), px(3.0)));
            assert_eq!(ring.size, button.size + gpui_kit::size(px(6.0), px(6.0)));
            window.hover("second", cx);
        })
        .unwrap();
        assert_eq!(rings(cx), [true, false], "the pointer moved");
        cx.update_window(window.into(), |_, window, cx| window.click("spot", cx)).unwrap();
        assert_eq!(rings(cx), [false, false], "a press");
    }

    /// With an offset of −2 the ring lies inside the border box, its outer edge on it.
    #[gpui_kit::test]
    fn an_inset_ring_lies_inside(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let window = cx.add_window(|window, cx| {
            let view: Entity<Two> = cx.new(|_| Two);
            Root::new(view, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            for _ in 0..3 {
                window.press("tab", cx);
            }
            window.render_frame(cx);
            let button = window.find("inset").bounds();
            let ring = window.within("inset").find("focus-ring").bounds();
            assert_eq!((ring.origin, ring.size), (button.origin, button.size));
        })
        .unwrap();
    }
}
