//! The cue list (`app/src/components/cuelist/`), virtualised: only the rows in view are built. Foundation: the
//! spike's one-line rows (number, title, script ref., type, running time and progress), the playhead, a click
//! sets it; until the region is ported.

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, Hsla, MouseButton, ScrollStrategy, SharedString, TestSupportExt,
    UniformListScrollHandle, Window, div, px, rgb, uniform_list,
};
use jq_core::Action;

use super::PanelId;
use super::frame::PanelFrame;
use crate::i18n::{self, t};
use crate::store::{Store, StoreEvent};
use crate::theme::{StyleExt, color, space, text};
use crate::widgets::{clock, progress};

const ROW_HEIGHT: f32 = 40.0;

/// Widths of the columns, in order (header and rows alike); `None` takes the rest.
const COLUMNS: [Option<f32>; 6] = [Some(20.0), Some(72.0), None, Some(140.0), Some(80.0), Some(200.0)];
const MARK: usize = 0;
const NUMBER: usize = 1;
const TITLE: usize = 2;
const SCRIPT: usize = 3;
const TYPE: usize = 4;
const STATUS: usize = 5;
/// Indentation of a group's cues, per level.
const INDENT: f32 = 14.0;

pub struct CueList {
    store: Entity<Store>,
    list: UniformListScrollHandle,
}

impl CueList {
    pub fn new(store: Entity<Store>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&store, |this, store, event, cx| match event {
            StoreEvent::PlayheadMoved(cue) => {
                if let Some(&row) = store.read(cx).show.as_ref().and_then(|show| show.index.get(cue)) {
                    this.list.scroll_to_item(row, ScrollStrategy::Center);
                }
            }
        })
        .detach();
        Self { store, list: UniformListScrollHandle::new() }
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let Some(row) = store.show.as_ref().and_then(|show| show.rows.get(i)) else {
            return div().into_any_element();
        };
        let id = row.id;
        let state = &store.state;
        let playhead = state.playhead == Some(id);
        let active = state.active(id);
        let background = if playhead {
            rgb(color::ROW_NEXT)
        } else if active.is_some() {
            rgb(color::ROW_RUNNING)
        } else {
            rgb(color::PANEL)
        };
        let status =
            active.map(|active| {
                let bar = if active.paused {
                    color::PAUSE
                } else if state.fading(id) {
                    color::FADE
                } else {
                    color::PROGRESS
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(space(1.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .mono()
                            .text(text::XS)
                            .text_color(rgb(color::FG_2))
                            .child(clock(active.elapsed))
                            .child(active.remaining.map_or(SharedString::from("∞"), |left| {
                                format!("-{}", clock(left)).into()
                            })),
                    )
                    .child(progress(active.progress, bar))
            });
        columns(
            div()
                .id(("cue", i))
                .test_support()
                .w_full()
                .h(px(ROW_HEIGHT))
                .bg(background)
                .border_b_1()
                .border_color(rgb(color::ROW_LINE))
                .hover(|style| style.bg(rgb(color::HOVER)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.store.read(cx).act(Action::SetPlayhead(id))),
                ),
        )
        .child(
            cell(MARK)
                .h_full()
                .border_l_4()
                .border_color(row.color.map_or(Hsla::transparent_black(), |colour| rgb(colour).into()))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(color::PRIMARY))
                .when(playhead, |this| this.child("▶")),
        )
        .child(
            cell(NUMBER)
                .truncate()
                .mono()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color::PRIMARY))
                .child(row.number.clone()),
        )
        .child(
            cell(TITLE)
                .pl(px(INDENT * row.depth as f32))
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(row.title.clone()),
        )
        .child(
            cell(SCRIPT).truncate().text(text::SM).text_color(rgb(color::FG_2)).child(row.script_ref.clone()),
        )
        .child(
            cell(TYPE)
                .truncate()
                .text(text::XS)
                .text_color(rgb(color::MUTED_FOREGROUND))
                .child(i18n::translate(&format!("type.{}", row.kind), &[])),
        )
        .child(cell(STATUS).children(status))
        .into_any_element()
    }
}

impl Render for CueList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.store.read(cx).show.as_ref().map_or(0, |show| show.rows.len());
        PanelFrame::new(PanelId::Cues.title())
            .child(
                columns(
                    div()
                        .id("header")
                        .test_support()
                        .flex_none()
                        .h(px(28.0))
                        .text(text::XS)
                        .text_color(rgb(color::DIM))
                        .border_b_1()
                        .border_color(rgb(color::LINE)),
                )
                .child(cell(MARK))
                .child(cell(NUMBER).child(t!("cuelist.col_number")))
                .child(cell(TITLE).child(t!("cuelist.col_title")))
                .child(cell(SCRIPT).child(t!("header_cue.script")))
                .child(cell(TYPE).child(t!("cuelist.col_type")))
                .child(cell(STATUS).child(t!("cuelist.col_status"))),
            )
            .child(
                uniform_list(
                    "cues",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                        range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.list)
                .flex_1(),
            )
    }
}

/// The columns of a row (and of the header).
fn columns<E: Styled + ParentElement>(element: E) -> E {
    element.flex().items_center().gap(space(3.0)).pr(space(3.0))
}

/// A cell of `column`: a fixed one never grows or shrinks with its content.
fn cell(column: usize) -> impl Styled + ParentElement + IntoElement {
    let cell = div().id(("col", column)).test_support().overflow_hidden();
    match COLUMNS[column] {
        Some(width) => cell.w(px(width)).flex_none(),
        None => cell.flex_1().min_w_0(),
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};
    use jq_backend::channel::Backend;
    use jq_show::{Cue, CueKind, Show};

    use super::*;
    use crate::model::{Active, ShowModel, View};

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Scene(Default::default()));
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    /// Every column starts and ends where the header's does, also in the playhead's row, a running cue's and a
    /// long one's. Text has no width in the headless test platform, so this checks the structure (columns, widths,
    /// gaps), not how long content would push columns (that is what `flex_none`/`min_w_0` in `cell` are for).
    #[gpui_kit::test]
    fn the_columns_line_up_with_the_header(cx: &mut TestAppContext) {
        let cues = vec![
            cue("1", "Short"),
            cue("6.6.3", &"A very long title that has to be cut off ".repeat(8)),
            cue("12", "Running"),
        ];
        let (playhead, running) = (cues[1].id, cues[2].id);
        let show = Show { cues, ..Show::default() };
        let view = View { name: "Show".into(), dirty: false, show, settings: Default::default() };
        let (tx, _rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| {
            let mut store = Store::new(Backend::new(tx), Some(ShowModel::new(view)));
            store.state.playhead = Some(playhead);
            store.state.active = vec![Active {
                cue: running,
                elapsed: 12.3,
                remaining: Some(4.5),
                progress: 0.7,
                paused: false,
            }];
            store
        });
        let window = cx.add_window(|_, cx| CueList::new(store, cx));
        // Through the untyped handle: `WindowHandle::update` would hold the view the frame renders.
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let header: Vec<_> = (0..COLUMNS.len())
                .map(|column| window.within("header").find(("col", column)).bounds())
                .collect();
            assert!(header[TITLE].size.width > px(100.0), "the title takes the room left: {header:?}");
            for i in 0..3usize {
                for (column, expected) in header.iter().enumerate() {
                    let bounds = window.within(("cue", i)).find(("col", column)).bounds();
                    assert_eq!(
                        (bounds.left(), bounds.right()),
                        (expected.left(), expected.right()),
                        "row {i}, column {column}"
                    );
                }
            }
        })
        .unwrap();
    }
}
