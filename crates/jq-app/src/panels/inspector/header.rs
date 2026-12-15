//! The head of the inspector, outside the tabs: colour, number and title, type and script reference; the link to other
//! cues. With several cues: how many and what they are, and the fields all of them can share here (colour, script
//! reference).

use crate::widgets::{Button, Colors};
use gpui_kit::component::Disableable;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, ContentMask, Context, FontWeight, Hsla, PathBuilder, Pixels, Role,
    TestSupportExt, Window, canvas, div, point, px, rgb, transparent_black,
};
use jq_backend::session::EditOp;
use jq_show::{Cue, CueKind};

use super::body::InspectorBody;
use super::edit::patch;
use crate::assets::Icon;
use crate::commands;
use crate::control::{CONTROL_KINDS, control_label, type_color, type_title};
use crate::cue::cue_label;
use crate::i18n::t;
use crate::panels::board::page_name;
use crate::theme::{StyleExt, color, font, radius, space, text};
use crate::widgets::{
    Choice, ColorField, PopoverExt, badge, button, clear_outline_content, icon, outline, parse_hex, select,
    text_input, text_with_icon,
};

impl InspectorBody {
    /// The [`color_swatch`] of the cues, striped also where they differ, that opens the colour field in a popover.
    fn swatch(&self, cx: &mut Context<Self>) -> AnyElement {
        let value = self.edit.value(|cue| cue.color.clone());
        let fill = value.clone().shown().flatten().as_deref().and_then(parse_hex);
        let locked = self.edit.locked();
        let this = cx.entity().downgrade();
        let setter = Self::setter(cx);
        color_swatch(fill, locked)
            .popover(gpui_kit::Anchor::TopLeft, move |window, cx| {
                let (value, locked) = this
                    .upgrade()
                    .map(|body| {
                        let body = body.read(cx);
                        (body.edit.value(|cue| cue.color.clone()), body.edit.locked())
                    })
                    .unwrap_or((value.clone(), locked));
                let mixed = value.is_mixed();
                let setter = setter.clone();
                cx.new(|cx| {
                    ColorField::new(
                        value.shown().flatten(),
                        mixed,
                        locked,
                        move |next, cx| {
                            setter.set(patch(move |cue| cue.color = next.clone()), false, cx);
                        },
                        window,
                        cx,
                    )
                })
            })
            .into_any_element()
    }

    /// "Script" (`text::XS`, `muted_foreground`) with its field (144 px, `space(7)` high, `text::XS`).
    fn script_field(&self) -> impl IntoElement {
        // `Input::h` sizes only a multi-line input; the frame's own height is the style's.
        let input = text_input(&self.script, self.edit.locked())
            .aria_label(t!("header_cue.script_ref"))
            .w(space(36.0))
            .py_0()
            .text_size(text::XS.size);
        div()
            .flex()
            .items_center()
            .gap(space(1.5))
            .text(text::XS)
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(t!("header_cue.script"))
            .child(Styled::h(input, space(7.0)))
    }

    /// The head and the linked-cues box or the hint for several cues.
    pub(super) fn header(&self, linked: &[Cue], cx: &mut Context<Self>) -> impl IntoElement {
        let swatch = self.swatch(cx);
        let locked = self.edit.locked();
        let head = div().flex().flex_col().gap(space(2.0)).px(space(4.0)).pt(space(3.0)).pb(space(2.5));
        let line = || div().flex().flex_wrap().items_center().gap_x(space(3.0)).gap_y(space(1.5));
        let head = match self.edit.single() {
            Some(cue) => {
                let scene = matches!(cue.kind, CueKind::Scene(_));
                // A cue of the soundboard has no number; the line below says where it is.
                let page = self.store.read(cx).show.as_ref().and_then(|show| {
                    let on = show.board_page(cue.id)?;
                    let at = show.pages().iter().position(|page| page.id == on.id)?;
                    Some(t!("board.page_of", page = page_name(on, at)))
                });
                let number = (!scene && page.is_none()).then(|| {
                    text_input(&self.number, locked)
                        .aria_label(t!("header_cue.number"))
                        .w(space(16.0))
                        .flex_none()
                        .text_center()
                        .font_family(font::MONO)
                        .text_color(rgb(color::PRIMARY))
                });
                let title = text_input(&self.title, locked)
                    .aria_label(t!("cuelist.col_title"))
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM);
                let kind: AnyElement = match cue.kind.control_kind() {
                    Some(kind) => {
                        let id = cue.id;
                        let store = self.store.clone();
                        let choices = CONTROL_KINDS
                            .iter()
                            .map(|&kind| Choice::new(kind, control_label(kind)))
                            .collect();
                        let choose = move |next, _: &mut Window, cx: &mut App| {
                            if next != kind {
                                let op = EditOp::SetCueType { ids: vec![id], kind: next };
                                store.update(cx, |store, cx| store.edit(op, |_, _| {}, cx));
                            }
                        };
                        div()
                            .w(space(40.0))
                            .child(
                                select("cue-type", choices, &kind, locked, t!("cuelist.col_type"), choose)
                                    // `space(7)` high as the script field beside it, or the row grows from a sound
                                    // cue's to a control cue's.
                                    .compact(),
                            )
                            .into_any_element()
                    }
                    None => {
                        badge("type-badge", type_title(&cue.kind), type_color(&cue.kind)).into_any_element()
                    }
                };
                head.child(
                    div().flex().items_center().gap(space(2.0)).child(swatch).children(number).child(title),
                )
                .child(line().child(kind).child(self.script_field()))
                .children(page.map(|page| {
                    div()
                        .id("board-page-of")
                        .flex()
                        .items_center()
                        .gap(space(1.5))
                        .text(text::XS)
                        .text_color(rgb(color::MUTED_FOREGROUND))
                        .child(icon(Icon::SquaresFour, px(14.0)))
                        .child(page)
                        .test_support()
                }))
                .when(scene, |this| {
                    this.child(
                        div()
                            .text(text::XS)
                            .text_color(rgb(color::MUTED_FOREGROUND))
                            .child(t!("header_cue.scene_hint")),
                    )
                })
            }
            None => {
                let cues = self.edit.cues();
                let badges = type_counts(cues).into_iter().enumerate().map(|(i, (kind, count))| {
                    badge(("type-count", i), format!("{count} × {}", type_title(kind)), type_color(kind))
                        .test_support()
                });
                head.child(
                    div().flex().items_center().gap(space(2.0)).child(swatch).child(
                        div()
                            .text(text::SM)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t!("header_cue.selected", count = cues.len())),
                    ),
                )
                .child(line().children(badges).child(self.script_field()))
            }
        };
        let below = match self.edit.single() {
            Some(cue) if !linked.is_empty() => Some(self.linked_box(cue, linked).into_any_element()),
            None => Some(
                div()
                    .mx(space(4.0))
                    .mb(space(2.5))
                    .text(text::XS)
                    .text_color(rgb(color::MUTED_FOREGROUND))
                    .child(t!("header_cue.multi_hint", count = self.edit.cues().len()))
                    .into_any_element(),
            ),
            Some(_) => None,
        };
        div().flex().flex_col().flex_none().child(head).children(below)
    }

    /// The cues the edited one is linked with and Unlink, in a box on `panel_2` bordered in `line`.
    fn linked_box(&self, cue: &Cue, linked: &[Cue]) -> impl IntoElement {
        let names = linked.iter().map(cue_label).collect::<Vec<_>>().join(", ");
        let text_ = t!("header_cue.linked", cues = names, count = linked.len() + 1);
        let store = self.store.clone();
        let id = cue.id;
        let unlink = outline("unlink", !self.edit.locked())
            .accessibility_label(t!("header_cue.unlink"))
            .min_h(space(7.0))
            .px(space(2.5))
            .flex_none()
            .rounded(radius::MD)
            .on_click(move |_, _, cx| {
                store.update(cx, |store, cx| commands::unlink_cues(store, vec![id], cx))
            })
            .child(clear_outline_content().child(t!("header_cue.unlink")));
        div()
            .id("linked")
            .role(Role::Group)
            .mx(space(4.0))
            .mb(space(2.5))
            .flex()
            .items_center()
            .gap(space(2.5))
            .rounded(radius::LG)
            .border_1()
            .border_color(rgb(color::LINE))
            .bg(rgb(color::PANEL_2))
            .px(space(3.0))
            .py(space(2.0))
            .text(text::XS)
            .text_color(rgb(color::FG_2))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .text_color(rgb(color::PRIMARY))
                    .child(icon(Icon::LinkSimple, px(16.0))),
            )
            .child(div().flex_1().min_w_0().child(text_with_icon(
                &text_,
                Icon::LinkSimpleBreak,
                px(12.0),
                rgb(color::DIM).into(),
                ".",
            )))
            .child(unlink)
    }
}

/// "2 × Sound", "1 × Playlist": each type of `cues` with how many there are, in order of appearance.
pub fn type_counts(cues: &[Cue]) -> Vec<(&CueKind, usize)> {
    let mut counts: Vec<(&CueKind, usize)> = Vec::new();
    for cue in cues {
        match counts.iter_mut().find(|(kind, _)| kind.type_name() == cue.kind.type_name()) {
            Some((_, count)) => *count += 1,
            None => counts.push((&cue.kind, 1)),
        }
    }
    counts
}

/// The colour swatch of a head: 14 × 32 px, bordered in `line_strong`, filled with the colour or with diagonal stripes
/// for none. What it opens is the caller's.
pub(super) fn color_swatch(fill: Option<Hsla>, locked: bool) -> Button {
    // The swatch keeps its look under the pointer and while pressed: the button's hover and press fill is the
    // swatch's own (or none over the stripes), its border the swatch's.
    let still = fill.unwrap_or(transparent_black());
    button("swatch", color::FG, None)
        .custom(
            Colors::new()
                .color(rgb(color::LINE_STRONG).into())
                .foreground(rgb(color::FG).into())
                .hover(still)
                .active(still),
        )
        .bg(still)
        .accessibility_label(t!("field.color"))
        .disabled(locked)
        .relative()
        .flex_none()
        .h(space(8.0))
        .w(space(3.5))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(color::LINE_STRONG))
        .p_0()
        .when(fill.is_none(), |this| {
            this.child(
                canvas(|_, _, _| {}, |bounds, _, window, _| stripes(bounds, window)).absolute().inset_0(),
            )
        })
}

/// Stripes in `line` rising to the right, 3 px wide and 6 px apart across them.
fn stripes(bounds: Bounds<Pixels>, window: &mut Window) {
    let across = std::f32::consts::SQRT_2;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let mut start = 0.0;
        // A band is where x + y lies between two sums; the sums step 6 px across the stripes.
        while start < width + height {
            let (from, to) = (start, start + 3.0 * across);
            let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
            let mut band = PathBuilder::fill();
            band.move_to(at(from, 0.0));
            band.line_to(at(to, 0.0));
            band.line_to(at(to - height, height));
            band.line_to(at(from - height, height));
            band.close();
            if let Ok(path) = band.build() {
                window.paint_path(path, rgb(color::LINE));
            }
            start += 6.0 * across;
        }
    });
}

#[cfg(test)]
mod tests {
    use jq_show::WaitCue;

    use super::*;

    #[test]
    fn several_cues_are_counted_by_type() {
        let wait = || Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        let scene = Cue::new(CueKind::Scene(Default::default()));
        let cues = vec![wait(), scene, wait()];
        let counts: Vec<_> =
            type_counts(&cues).into_iter().map(|(kind, count)| (kind.type_name(), count)).collect();
        assert_eq!(counts, [("wait", 2), ("scene", 1)]);
    }
}
