//! The lines beside the cue list's rows: the chain arrows from one cue to the next one it starts, and the rails of open
//! groups.
//!
//! An open group's chain to the cue after it would run across its cues and their own chains, so it goes through a
//! portal: from the group's row down into a ring on its bottom edge, and out of a ring on the top edge of the cue it
//! starts. A ring is drawn by the lower of the two rows, which paints over the upper.
//!
//! Chain arrows run from one row's middle to the next one's, over the row line. Rows paint in order, so a row would
//! cover the arrow coming down into it from the row above: the row an arrow points to draws it (reaching up into the
//! row above, which has been painted already).

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Div, FontWeight, Hsla, PathBuilder, TestSupportExt, canvas, div, point, px, rgb};

use super::grid::{CUE_ROW, Col, LEFT};
use super::look::{Arrow, Context, CueLook, Nesting, arrow_past};
use super::rows::Phase;
use crate::theme::{alpha, color, radius, space};

pub(super) fn chain_colour(waiting: bool) -> Hsla {
    rgb(if waiting { color::PRIMARY } else { color::DIM }).into()
}

/// The x of a chain line's middle in a row: 6 px from the column's left.
const CHAIN_X: f32 = LEFT + 6.0;

/// A vertical chain line from `top` to `bottom`, stroked 1.5 px wide: a path, which is smoothed (a 1.5 px quad comes
/// out a pixel thin).
pub(super) fn line(top: f32, bottom: f32, colour: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = bounds.origin.x + px(6.0);
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(point(x, bounds.origin.y));
            path.line_to(point(x, bounds.origin.y + px(bottom - top)));
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(top))
    .w(px(12.0))
    .h(px(bottom - top))
    .into_any_element()
}

/// How wide a chain's portal is (see the module documentation).
pub(super) const PORTAL: f32 = 8.0;

/// A chain's portal: a ring centred on the row's top edge (the lines end at its rim), filled with the panel so it covers
/// the row line and the playhead's frame there.
pub(super) fn portal_ring(colour: Hsla) -> impl IntoElement + use<> {
    div()
        .id("chain-portal")
        .test_support()
        .absolute()
        .left(px(CHAIN_X - PORTAL / 2.0))
        .top(px(-PORTAL / 2.0))
        .size(px(PORTAL))
        .rounded(radius::FULL)
        .bg(rgb(color::PANEL))
        .border_1()
        .border_color(colour)
}

/// The dot a chain starts at.
fn dot(y: f32, colour: Hsla) -> Div {
    div().absolute().left(px(CHAIN_X - 2.5)).top(px(y - 2.5)).size(px(5.0)).rounded(radius::FULL).bg(colour)
}

/// An arrowhead with its tip at `tip`, 6 px wide and 5 px high.
pub(super) fn head(tip: f32, colour: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let origin = bounds.origin;
            let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
            let mut path = PathBuilder::stroke(px(1.5));
            path.move_to(at(3.0, 0.0));
            path.line_to(at(6.0, 5.0));
            path.line_to(at(9.0, 0.0));
            if let Ok(path) = path.build() {
                window.paint_path(path, colour);
            }
        },
    )
    .absolute()
    .left(px(LEFT))
    .top(px(tip - 5.0))
    .w(px(12.0))
    .h(px(6.0))
    .into_any_element()
}

/// The label on a chain arrow, centred on `y`: one line of 16 px, or two closer ones.
fn arrow_label(arrow: &Arrow, y: f32) -> Div {
    let (border, foreground) =
        if arrow.waiting { (color::PRIMARY, color::PRIMARY) } else { (color::LINE_STRONG, color::FG_2) };
    let lines = arrow.label.lines().count() as f32;
    let line_height = if lines > 1.0 { 11.0 } else { 16.0 };
    div()
        .absolute()
        .left(px(LEFT + 10.0))
        .top(px(y - 1.0 - lines * line_height / 2.0))
        .rounded(radius::SM)
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(color::PANEL))
        .px(space(1.0))
        .text_size(px(10.0))
        .line_height(px(line_height))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_center()
        .text_color(rgb(foreground))
        .child(arrow.label.clone())
}

/// The middle of a cue row's content box (half the height of its stretched first cell).
pub(super) const MIDDLE: f32 = 6.0 + (CUE_ROW - 13.0) / 2.0;

/// How far a group's cues are indented per group around them: the caret and the room after it, so their titles
/// start under the group's.
pub const INDENT: f32 = 24.0;

/// A group's caret button, square.
pub const CARET: f32 = 20.0;

/// A group's rail: its width (the 2 px borders of its end), how far from the bottom of the group's last row it turns, and how long the turn is.
const RAIL: f32 = 2.0;
const RAIL_TURN: f32 = 8.0;
const RAIL_FOOT: f32 = 8.0;
/// The radius of the rail's turn.
const RAIL_ROUND: f32 = 6.0;

/// The colour of the rails (also the group dialog's) and how strongly the rows of an open group are tinted (with `primary`).
pub fn rail_colour() -> Hsla {
    alpha(color::PRIMARY, 0.45)
}

/// The rails beside a row of an open group ([`Nesting`]): one per group around it, from the group's caret down the
/// row, turning right at its bottom where the group ends; under an open group's own caret, the start of its rail.
pub(super) fn rails(nesting: &Nesting) -> Vec<Div> {
    let x = |level: usize| Col::Title.left() + level as f32 * INDENT + (CARET - RAIL) / 2.0;
    let rail = |level: usize, top: f32, bottom: f32| {
        div().absolute().left(px(x(level))).top(px(top)).w(px(RAIL)).h(px(bottom - top)).bg(rail_colour())
    };
    let ends_from = nesting.depth.saturating_sub(nesting.ends);
    let mut drawn = Vec::new();
    for level in 0..nesting.depth {
        if level < ends_from {
            drawn.push(rail(level, 0.0, CUE_ROW));
        } else {
            // The group ends here: down, round the corner and a foot to the right, one stroke (two pieces would
            // overlap at the corner, which their translucent colour shows).
            drawn.push(
                div()
                    .absolute()
                    .left(px(x(level)))
                    .top_0()
                    .w(px(RAIL_FOOT))
                    .h(px(CUE_ROW - RAIL_TURN))
                    .border_l_2()
                    .border_b_2()
                    .rounded_bl(px(RAIL_ROUND))
                    .border_color(rail_colour()),
            );
        }
    }
    if nesting.opens {
        drawn.push(rail(nesting.depth, MIDDLE + CARET / 2.0 + 2.0, CUE_ROW));
    }
    drawn
}

/// The chain arrows a cue row draws (see the module documentation).
pub(super) fn chains(look: &CueLook) -> Vec<AnyElement> {
    let mut drawn = Vec::new();
    if let Some(waiting) = look.through {
        // From a scene marker above: a line from the top with the head.
        let colour = chain_colour(waiting);
        drawn.push(line(0.0, 21.0, colour));
        drawn.push(head(22.0, colour));
    }
    if let Some(arrow) = &look.portal_out {
        // Into the portal at the bottom: the chain goes on at the cue after the group's.
        let colour = chain_colour(arrow.waiting);
        drawn.push(dot(MIDDLE, colour).into_any_element());
        drawn.push(line(MIDDLE, CUE_ROW - PORTAL / 2.0, colour));
        drawn.push(arrow_label(arrow, (MIDDLE + CUE_ROW) / 2.0).into_any_element());
    }
    if let Some(waiting) = look.portal_entry {
        drawn.push(portal_ring(chain_colour(waiting)).into_any_element());
    }
    if let Some(waiting) = look.portal_in {
        // Out of the portal on the top edge, into the row.
        let colour = chain_colour(waiting);
        drawn.push(portal_ring(colour).into_any_element());
        drawn.push(line(PORTAL / 2.0, 21.0, colour));
        drawn.push(head(22.0, colour));
    }
    if let Some(arrow) = &look.outgoing_to_scene {
        // To the scene marker below, which carries the chain on.
        let colour = chain_colour(arrow.waiting);
        drawn.push(dot(MIDDLE, colour).into_any_element());
        drawn.push(line(MIDDLE, MIDDLE + 24.0, colour));
        drawn.push(arrow_label(arrow, MIDDLE + 12.0).id("chain-to-scene").test_support().into_any_element());
    }
    drawn
}

/// The chain arrow from the row above (see [`CueLook::incoming`]): from its middle, dot, line, head, the label on the
/// row line.
pub(super) fn incoming(look: &CueLook) -> Vec<AnyElement> {
    look.incoming.as_ref().map(|arrow| full_arrow(arrow, MIDDLE - CUE_ROW, "chain-label")).unwrap_or_default()
}

/// A chain arrow from a cue row's middle at `start` into the middle of the next row; its label found by `id` in tests.
pub(super) fn full_arrow(arrow: &Arrow, start: f32, id: &'static str) -> Vec<AnyElement> {
    let colour = chain_colour(arrow.waiting);
    vec![
        dot(start, colour).into_any_element(),
        line(start, start + 45.0, colour),
        head(start + 46.0, colour),
        arrow_label(arrow, start + 24.0).id(id).test_support().into_any_element(),
    ]
}

/// The chain arrows of the floating copy of the cue row `look` (list index `i`), over it and not cut off by its rounded
/// frame: its own arrow down into the row below (the full one, or the short one into a scene marker; a group's past its
/// cues, which are dragged with it) and the one coming in through a scene marker above. None for several cues.
pub fn floating_chains(i: usize, look: &CueLook, phase: &Phase, now: &Context) -> Div {
    let layer = div().absolute().inset_0();
    if phase.content() < 1.0 {
        return layer;
    }
    let own = arrow_past(i, now)
        .map(|arrow| full_arrow(&arrow, MIDDLE, "floating-chain-label"))
        .unwrap_or_default();
    layer.children(own).children(chains(look))
}
