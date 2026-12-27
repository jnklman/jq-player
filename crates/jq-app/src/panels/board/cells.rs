//! The soundboard's grid: its buttons, its empty cells, and what stands there without a page.

use std::collections::HashMap;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, BoxShadow, ClickEvent, Context, ElementId, Entity, KeyDownEvent, MouseButton,
    ScrollHandle, TestSupportExt, TouchPressEvent, Window, canvas, div, point, px, rgb,
};
use jq_core::Action;
use jq_core::press_of;
use jq_show::{BoardButton, BoardPage, ButtonId, Cell, PageId};

use super::dragging::{Dragged, Dragging, Ghost, cell_size};
use super::look::{self, ButtonLook, Face, LEAST, Scale};
use super::presses::Presser;
use super::{GAP, PAD, Soundboard};
use crate::assets::Icon;
use crate::board::{self, Pick};
use crate::i18n::t;
use crate::store::{ClickKey, Store};
use crate::theme::{DISABLED, StyleExt, alpha, color, radius, space, text};
use crate::widgets::{
    LEDGE, Tip, TipExt, focus_handle, focus_outline, focus_visible, icon, ledge, outline, sunk,
};

impl Soundboard {
    /// An empty cell: while editing it can be selected and filled, else it is only outlined.
    fn empty_cell(&self, page: PageId, cell: Cell, index: usize, editing: bool, cx: &App) -> AnyElement {
        let id = ElementId::from(("board-cell", index));
        let place = div().id(id).size_full().rounded(radius::LG).border_1();
        if !editing {
            return place.border_color(rgb(color::ROW_LINE)).into_any_element();
        }
        let selected = self.store.read(cx).board == Some(Pick::Cell(page, cell));
        let select = |store: Entity<Store>| {
            move |_: &gpui_kit::MouseDownEvent, _: &mut Window, cx: &mut App| {
                store.update(cx, |store, cx| store.pick(Pick::Cell(page, cell), cx))
            }
        };
        place
            .role(gpui_kit::Role::Button)
            .aria_label(t!("board.empty_cell", column = cell.column + 1, row = cell.row + 1))
            .flex()
            .items_center()
            .justify_center()
            .border_dashed()
            .border_color(rgb(if selected { color::PRIMARY } else { color::LINE_STRONG }))
            .text_color(rgb(if selected { color::PRIMARY } else { color::DIM }))
            .hover(|style| style.bg(rgb(color::HOVER)))
            .on_mouse_down(MouseButton::Left, select(self.store.clone()))
            .on_mouse_down(MouseButton::Right, select(self.store.clone()))
            .child(icon(Icon::Plus, px(14.0)))
            .test_support()
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn button(
        &self,
        button: &BoardButton,
        look: &ButtonLook,
        grid_of: (u8, u8),
        index: usize,
        scale: Scale,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (id, cue, does) = (button.id, look.cue, press_of(button));
        // (A press is sent all the same: refused, it shows at the bar of the two computers.)
        let operated = self.store.read(cx).operated();
        // Where it would go, as a dragged row of the cue list: tinted, what is in it faded.
        let dragged = self.dragging.is_some_and(|dragging| dragging.button == id);
        let selected = editing && !dragged && self.store.read(cx).board == Some(Pick::Button(id));
        let down = self.pressed.iter().any(|pressed| pressed.button == id);
        let face = Face::of(look);
        let focus = focus_handle(format!("board-button-{}-focus", id.0), window, cx);
        let ring = focus_visible(&focus, window, cx);
        // As the transport buttons do.
        let sunk = sunk(format!("board-button-{}", id.0), down, window, cx);
        let release = cue.filter(|_| look.releases);
        let element = face_box(BaseButton::new(("board-button", index)), &face, scale)
            .accessibility_label(look.label())
            .track_focus(&focus)
            .hover(|style| style.bg(face.hover))
            .when(dragged, |this| this.opacity(0.3))
            // What runs keeps its look: only what could be started fades.
            .when(!operated && look.doing == look::Doing::Nothing, |this| this.opacity(DISABLED))
            .map(|this| if operated { this.cursor_pointer() } else { this.cursor_not_allowed() })
            .top(sunk)
            .shadow(vec![ledge(face.ledge, sunk)])
            .children(look::content(look, &face, scale, selected, editing));
        // Beside the button, which clips what is in it.
        let focused = ring.then(|| focus_outline(radius::LG, 1.0));
        // What its warning sign stands for, and its "FX" (not in the show, where a pointer rests on a button to press it).
        let mut told = look.warnings.clone();
        told.extend(look.effects.as_ref().filter(|_| editing).map(|effects| effects.tip.clone()));
        let wrap = div()
            .id(("board-cell", index))
            .relative()
            .size_full()
            .when(dragged, |this| this.rounded(radius::LG).bg(alpha(color::PRIMARY, 0.1)))
            .when(!told.is_empty(), |this| this.with_tip(Tip::new(told.join("\n"))));
        if !editing {
            let store = self.store.clone();
            let element = element
                // A finger presses it as it comes down; where the grid scrolls, once it has rested for a moment or
                // lifts, as one that moves at once scrolls.
                .touch_press(scrolls(&self.scroll))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        // No focus from a press: the keys stay the window's.
                        window.prevent_default();
                        this.press(Presser::Mouse, id, does, release, cx);
                    }),
                )
                .on_touch_press(cx.listener(move |this, e: &TouchPressEvent, _, cx| {
                    this.press(Presser::Finger(e.id), id, does, release, cx);
                }))
                // An accessibility client's click: the pointer's and the keys' presses already started it.
                .on_click(move |e, _, cx| {
                    if let ClickEvent::Keyboard(_) = e {
                        store.read(cx).act(does);
                    }
                });
            return wrap
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    if this.press_key(e, id, does, release, cx) {
                        window.prevent_default();
                        cx.stop_propagation();
                    }
                }))
                // Its release is no click.
                .capture_key_up(|e, window, _| {
                    if ClickKey::of(&e.keystroke.key).is_some() {
                        window.prevent_default();
                    }
                })
                .child(element)
                .children(focused)
                .into_any_element();
        }
        let select = |store: Entity<Store>| {
            move |_: &gpui_kit::MouseDownEvent, window: &mut Window, cx: &mut App| {
                window.prevent_default();
                store.update(cx, |store, cx| store.pick(Pick::Button(id), cx))
            }
        };
        let clicked = self.store.clone();
        let play = cue.filter(|_| selected).map(|cue| {
            let running = look.doing != look::Doing::Nothing;
            let (glyph, name, action) = if running {
                (Icon::StopFill, t!("type.stop"), Action::StopCue(cue))
            } else {
                (Icon::PlayFill, t!("board.play"), Action::StartCue(cue))
            };
            let store = self.store.clone();
            // Where the key is otherwise, centred on the bottom line.
            div().absolute().right(scale.pad).bottom(scale.pad - px(2.0)).child(
                crate::widgets::icon_button("board-play", glyph, 14.0, true)
                    .size(scale.small.line + px(4.0))
                    .bg(alpha(0x000000, 0.4))
                    .accessibility_label(name)
                    .on_click(move |_, _, cx| store.read(cx).act(action)),
            )
        });
        let (this, store, grid) = (cx.entity().downgrade(), self.store.clone(), self.grid.clone());
        let over_grid = self.over_grid.clone();
        let (columns, rows) = grid_of;
        let grip = look::grip(scale).on_drag(Dragged(id), move |_, _, window, cx| {
            let _ = this.update(cx, |this, cx| {
                this.dragging = Some(Dragging { button: id, over: None });
                cx.notify();
            });
            let size = cell_size(grid.get(), columns, rows);
            over_grid.set(true);
            let window = window.window_handle().window_id();
            cx.new(|cx| Ghost::new(window, store.clone(), id, size, over_grid.clone(), cx))
        });
        wrap.child(
            element
                .child(grip.test_support())
                .on_mouse_down(MouseButton::Left, select(self.store.clone()))
                .on_mouse_down(MouseButton::Right, select(self.store.clone()))
                .on_click(move |e, _, cx| {
                    if matches!(e, ClickEvent::Keyboard(_)) {
                        clicked.update(cx, |store, cx| store.pick(Pick::Button(id), cx));
                    }
                }),
        )
        .children(play)
        .children(selected.then(selection_ring))
        .children(focused)
        .into_any_element()
    }

    /// The grid of the open page.
    pub(super) fn grid(
        &self,
        page: &BoardPage,
        looks: &HashMap<ButtonId, ButtonLook>,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (width, height) = cell_size(self.grid.get(), page.columns, page.rows);
        let scale = Scale::of(width, height);
        let filling = self.files_cells(page, cx);
        let rows: Vec<_> = (0..page.rows)
            .map(|row| {
                let cells = (0..page.columns).map(|column| {
                    let cell = Cell::new(column, row);
                    let index = usize::from(row) * usize::from(page.columns) + usize::from(column);
                    let content =
                        match page.at(cell).and_then(|button| Some((button, looks.get(&button.id)?))) {
                            Some((button, look)) => self.button(
                                button,
                                look,
                                (page.columns, page.rows),
                                index,
                                scale,
                                editing,
                                window,
                                cx,
                            ),
                            None => self.empty_cell(page.id, cell, index, editing, cx),
                        };
                    let fills = filling.contains(&cell).then(|| {
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(radius::LG)
                            .border_2()
                            .border_color(rgb(color::PRIMARY))
                            .bg(alpha(color::PRIMARY, 0.2))
                    });
                    div().relative().flex_1().w(px(0.0)).h_full().child(content).children(fills)
                });
                div().flex().flex_1().h(px(0.0)).gap(px(GAP)).children(cells.collect::<Vec<_>>())
            })
            .collect();
        let least = |count: u8, size: f32| px(f32::from(count) * (size + GAP) - GAP);
        let measured = self.grid.clone();
        let areas = [&self.scroll, &self.tabs_scroll].map(|handle| (handle.clone(), scrolls(handle)));
        let this = cx.entity().downgrade();
        let (columns, count, on) = (page.columns, page.rows, page.id);
        let grid = div()
            .id("board-grid")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let before = measured.replace(bounds);
                        let scale = |bounds| {
                            let (width, height) = cell_size(bounds, columns, count);
                            Scale::of(width, height)
                        };
                        // Drawn again where the texts get another size, or a finger on a button or a tab does
                        // something else.
                        let changed = areas.iter().any(|(handle, before)| scrolls(handle) != *before);
                        if scale(before) != scale(bounds) || changed {
                            let this = this.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = this.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(rows)
            .when(editing, |this| {
                this.on_drag_move(cx.listener(Self::drag_moved)).on_drop(cx.listener(
                    move |this, drag: &Dragged, window, cx| {
                        if let Some(cell) = this.cell_under(window.mouse_position(), cx) {
                            this.dropped(drag.0, on, cell, cx);
                        }
                    },
                ))
            })
            .test_support();
        // Room at the bottom for the ledge.
        div()
            .size_full()
            .min_w(least(page.columns, LEAST.0) + px(2.0 * PAD))
            .min_h(least(page.rows, LEAST.1) + px(2.0 * PAD + LEDGE))
            .p(px(PAD))
            .pb(px(PAD + LEDGE))
            .child(grid)
            .into_any_element()
    }

    /// Without a page: what the panel is for, and in edit mode the button that makes the first one.
    pub(super) fn no_pages(&self, editing: bool) -> AnyElement {
        let store = self.store.clone();
        let text_ = if editing { t!("board.none_edit") } else { t!("board.none") };
        div()
            .id("board-none")
            .flex()
            .flex_col()
            .items_start()
            .gap(space(3.0))
            .p(space(4.0))
            .text(text::arbitrary(13.0))
            .text_color(rgb(color::MUTED_FOREGROUND))
            .child(text_)
            .when(editing, |this| {
                this.child(
                    outline("board-first-page", true)
                        .labelled_with(icon(Icon::Plus, px(14.0)), t!("board.add_page"))
                        .on_click(move |_, _, cx| store.update(cx, board::add_page)),
                )
            })
            .test_support()
            .into_any_element()
    }
}

/// The box of a button, on its face.
pub(super) fn face_box<E: Styled>(element: E, face: &Face, scale: Scale) -> E {
    element
        .size_full()
        .relative()
        .flex()
        .flex_col()
        .items_start()
        .justify_between()
        .overflow_hidden()
        .rounded(radius::LG)
        .bg(face.fill)
        .p(scale.pad)
}

/// Whether the grid is larger than its area, as it was last laid out.
pub(super) fn scrolls(handle: &ScrollHandle) -> bool {
    let most = handle.max_offset();
    most.x >= px(1.0) || most.y >= px(1.0)
}

/// The ring around the selected button and its ledge: 2 px, with a gap of 2 px. A border, not a shadow: that keeps the
/// button's corners however far it spreads, so the gap would grow in them.
fn selection_ring() -> impl IntoElement {
    let reach = px(4.0);
    div()
        .absolute()
        .top(-reach)
        .left(-reach)
        .right(-reach)
        .bottom(-(reach + px(LEDGE)))
        .rounded(radius::LG + reach)
        .border_2()
        .border_color(rgb(color::PRIMARY))
}

pub(super) fn inner_ring(colour: u32, width: f32) -> BoxShadow {
    BoxShadow {
        color: rgb(colour).into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(0.0),
        spread_radius: px(width),
        inset: true,
    }
}
