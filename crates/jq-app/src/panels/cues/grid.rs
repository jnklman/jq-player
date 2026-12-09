//! The columns of the cue list (`grid.ts`), shared by its header, rows and end row: `grid-cols-[44px_28px_52px_
//! minmax(0,1.4fr)_minmax(0,1.2fr)_70px_200px_16px] gap-3 pr-4 pl-2 min-w-175`. The first column holds the chain
//! arrows, the second the playhead mark, the last the drag handle (edit mode). As a flex row: fixed columns keep
//! their width, the two `fr` columns share the rest from a zero basis, as the grid does.

use gpui_kit::prelude::*;
use gpui_kit::{Div, Stateful, TestSupportExt, px};

use crate::theme::space;

/// Row heights including the bottom border: cue rows and the end row, the lower scene markers, the header.
pub const CUE_ROW: f32 = 48.0;
pub const SCENE_ROW: f32 = 32.0;
pub const HEADER: f32 = 32.0;
/// The rows' least width (`min-w-[700px]`): narrower, the list scrolls sideways.
pub const MIN_WIDTH: f32 = 700.0;
/// Room under the last row (`pb-3`).
pub const BOTTOM: f32 = 12.0;

/// `gap-3`, `pl-2`.
pub const GAP: f32 = 12.0;
pub const LEFT: f32 = 8.0;

/// A column of the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Chain,
    Mark,
    Number,
    Title,
    Script,
    Type,
    Status,
    Handle,
}

impl Col {
    pub const ALL: [Col; 8] =
        [Col::Chain, Col::Mark, Col::Number, Col::Title, Col::Script, Col::Type, Col::Status, Col::Handle];

    /// Fixed width or the share (`fr`) of the room left.
    fn width(self) -> Result<f32, f32> {
        match self {
            Col::Chain => Ok(44.0),
            Col::Mark => Ok(28.0),
            Col::Number => Ok(52.0),
            Col::Title => Err(1.4),
            Col::Script => Err(1.2),
            Col::Type => Ok(70.0),
            Col::Status => Ok(200.0),
            Col::Handle => Ok(16.0),
        }
    }

    pub fn index(self) -> usize {
        Col::ALL.iter().position(|&col| col == self).unwrap_or_default()
    }
}

/// A row of the grid: its cells go in with [`cell`] (or [`span`]).
pub fn grid(row: Div) -> Div {
    row.flex().items_center().gap(space(3.0)).pl(space(2.0)).pr(space(4.0)).min_w(px(MIN_WIDTH))
}

/// The cell of `col`, found by `("col", index)` in tests (a mark that fills it: `test_support` changes an
/// element's type in tests, so it is the last call on an element).
pub fn cell(col: Col) -> Stateful<Div> {
    let mark =
        gpui_kit::div().id(("col", col.index())).absolute().top_0().left_0().size_full().test_support();
    let cell = div_min().id(("cell", col.index())).relative().child(mark);
    match col.width() {
        Ok(width) => cell.flex_none().w(px(width)),
        Err(share) => cell.flex_basis(px(0.0)).flex_grow(share).flex_shrink(1.0),
    }
}

/// One cell across the columns `from` to `to` (a scene marker's heading, `col-span-5`).
pub fn span(from: Col, to: Col) -> Div {
    let cols = &Col::ALL[from.index()..=to.index()];
    let (mut fixed, mut share) = (GAP * (cols.len() - 1) as f32, 0.0);
    for col in cols {
        match col.width() {
            Ok(width) => fixed += width,
            Err(part) => share += part,
        }
    }
    div_min().flex_basis(px(fixed)).flex_grow(share).flex_shrink(1.0)
}

fn div_min() -> Div {
    gpui_kit::div().min_w_0()
}
