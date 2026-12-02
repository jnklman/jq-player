//! The frame of a panel (`app/src/components/layout/PanelFrame.svelte`): title row, optionally with actions on the
//! right, over the content, which handles its own scrolling. The title keeps its width (up to 3/5 of the row).
//! With `fit`, the content keeps its natural height and the layout gives the panel that much room.

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, FontWeight, SharedString, ViewElement, Window, div, relative, rgb};

use crate::theme::{StyleExt, color, radius, space, text};

pub struct PanelFrame {
    title: SharedString,
    fit: bool,
    actions: Vec<AnyElement>,
    content: Vec<AnyElement>,
}

impl PanelFrame {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into(), fit: false, actions: Vec::new(), content: Vec::new() }
    }

    /// The content keeps its natural height.
    pub fn fit(mut self) -> Self {
        self.fit = true;
        self
    }
}

impl ParentElement for PanelFrame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.content.extend(elements);
    }
}

impl RenderOnce for PanelFrame {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(space(3.0))
            .border_b_1()
            .border_color(rgb(color::LINE))
            .px(space(4.0))
            .py(space(3.0))
            .child(
                div()
                    .max_w(relative(0.6))
                    .flex_none()
                    .truncate()
                    .text(text::SM)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .children(self.actions);
        let body = div().flex().flex_col().min_h_0().min_w_0().children(self.content);
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(color::PANEL))
            .rounded(radius::XL)
            .border_1()
            .border_color(rgb(color::LINE))
            .child(head)
            .child(if self.fit { body } else { body.flex_1() })
    }
}

// By hand: `#[derive(IntoElement)]` names the crate `gpui`, which gpui-kit renames.
impl IntoElement for PanelFrame {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}
