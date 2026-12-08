//! The cue list (`app/src/components/cuelist/CueList.svelte`): the main list's cues (a group is one row) under the
//! header of column titles, then the end row; virtualised, so only the rows in view are built. The toolbar sits in
//! the panel's title row ([`toolbar`]); the rows are [`rows`], their columns [`grid`].
//!
//! - A click selects (Ctrl and Shift add in edit mode), a double click moves the playhead; a click beside the rows
//!   clears the selection unless it is linked to the playhead.
//! - The list follows the playhead when it moves to a row that is not in view with the three rows after it, and
//!   shows the row the selection reaches (keys, "Go to", what was added or pasted), clear of the scene marker stuck
//!   over the top.
//! - The scene marker above the first row in view sticks to the top until the next one pushes it out
//!   (`position: sticky` in the web UI, here a copy drawn over the list).
//! - The mouse wheel scrolls, or moves the selection or the playhead one cue per notch (`settings.wheel`);
//!   Ctrl + wheel always scrolls.
//!
//! The header stays above the scrolling rows instead of sticking inside them; the list does not scroll sideways
//! (the layout gives the panel the rows' least width). Context menu and drag and drop are later steps: the rows'
//! handles are there, the list builds nothing that stands in their way.

pub mod grid;
pub mod menu;
pub mod rows;
pub mod status;
pub mod toolbar;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, DispatchPhase, ElementId, Entity, HitboxBehavior, MouseButton, Pixels, ScrollDelta,
    ScrollEvent, Size, Subscription, TestSupportExt, Window, canvas, div, point, px, size,
};
use jq_core::{Action, SelectionMode, WheelMode};
use jq_show::CueId;

use self::grid::{BOTTOM, CUE_ROW, SCENE_ROW};
use self::rows::{CueLook, Relations, SceneLook, is_scene};
use self::toolbar::Toolbar;
use super::PanelId;
use super::frame::PanelFrame;
use crate::layout::Mode;
use crate::selection::Move;
use crate::store::{Scroll, Store, StoreEvent};
use crate::widgets::{Glider, HoverBar, NOTCH, WHEEL_GLIDE, context_menu, duration_for};

/// How many rows after the playhead's the list keeps in view (`ROW_OFFSET`).
const FOLLOW_ROWS: usize = 3;
/// Wheel travel per step in the wheel's selection and playhead modes (`WHEEL_STEP_PX`).
const WHEEL_STEP: f32 = 40.0;
/// What the list keeps free under a row it shows for the selection, and above it (`revealRow`).
const REVEAL_BELOW: f32 = 12.0;
const REVEAL_AIR: f32 = 4.0;

/// The rows' places, from the list alone; built again with each new view.
struct Places {
    revision: u64,
    count: usize,
    sizes: Rc<Vec<Size<Pixels>>>,
    /// Where each row starts, the end row's included.
    tops: Vec<f32>,
    /// The rows of scene markers.
    scenes: Vec<usize>,
    relations: Rc<Relations>,
}

impl Places {
    fn of(list: &[jq_show::Cue], revision: u64) -> Self {
        let heights: Vec<f32> = list
            .iter()
            .map(|cue| if is_scene(cue) { SCENE_ROW } else { CUE_ROW })
            .chain(std::iter::once(CUE_ROW + BOTTOM))
            .collect();
        let mut tops = Vec::with_capacity(heights.len());
        let mut top = 0.0;
        for height in &heights {
            tops.push(top);
            top += height;
        }
        Self {
            revision,
            count: list.len(),
            sizes: Rc::new(heights.iter().map(|&height| size(px(0.0), px(height))).collect()),
            tops,
            scenes: list.iter().enumerate().filter(|(_, cue)| is_scene(cue)).map(|(i, _)| i).collect(),
            relations: Rc::new(Relations::of(list)),
        }
    }

    fn height(&self, i: usize) -> f32 {
        self.sizes.get(i).map_or(0.0, |size| f32::from(size.height))
    }

    fn total(&self) -> f32 {
        self.tops.last().map_or(0.0, |top| top + self.height(self.tops.len() - 1))
    }

    /// What covers the top of the list where row `i` ends up there: the nearest scene marker above a cue's row,
    /// stuck (`rowScrollDelta`).
    fn cover(&self, i: usize) -> f32 {
        let above = self.scenes.partition_point(|&scene| scene < i);
        if self.scenes.contains(&i) || above == 0 { 0.0 } else { SCENE_ROW }
    }

    /// The scene marker stuck over the top at `scrolled` (how far the list is scrolled down): its row, where it is
    /// drawn and how far its chain line is drawn back.
    fn stuck(&self, scrolled: f32) -> Option<(usize, f32, f32)> {
        let above = self.scenes.partition_point(|&scene| self.tops[scene] < scrolled);
        let scene = *self.scenes.get(above.checked_sub(1)?)?;
        let natural = self.tops[scene] - scrolled;
        let next = self.scenes.get(above).map_or(f32::INFINITY, |&next| self.tops[next] - scrolled);
        let at = (next - SCENE_ROW).min(0.0);
        (at > -SCENE_ROW).then(|| {
            let cut =
                ((at - natural).max(0.0) * rows::THROUGH_LINE / rows::INCOMING_TIP).min(rows::THROUGH_LINE);
            (scene, at, cut)
        })
    }
}

/// How far to scroll so a row at `top` (in the viewport) of `height` is wholly in view (`rowScrollDelta`): 0 if it
/// is, negative upwards. `cover` is hidden at the top, `below` kept free under the row where the list is tall
/// enough, `air` above it.
pub fn scroll_delta(top: f32, height: f32, viewport: f32, cover: f32, below: f32, air: f32) -> f32 {
    let free = if viewport > cover + air + height + below { below } else { 0.0 };
    let (first, last) = (cover + air, viewport - free);
    if top < first {
        top - first
    } else if top + height > last {
        top + height - last
    } else {
        0.0
    }
}

pub struct CueList {
    store: Entity<Store>,
    toolbar: Entity<Toolbar>,
    list: VirtualListScrollHandle,
    places: Option<Places>,
    /// The playhead the list last followed (`followed`).
    followed: Option<CueId>,
    /// A row to show once the list has been laid out, and how.
    reveal: Option<(CueId, Scroll)>,
    /// The smooth scroll in progress; shared with the wheel's handler.
    glider: Rc<RefCell<Glider>>,
    /// How far the list can be scrolled, for the wheel's handler.
    most: Rc<Cell<f32>>,
    /// Wheel travel not yet a step.
    wheel: Rc<Cell<f32>>,
    /// When the scrollbar shows.
    bar: HoverBar,
    _subscriptions: Vec<Subscription>,
}

impl CueList {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let toolbar = cx.new(|cx| Toolbar::new(store.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this, _, event, cx| {
                if let StoreEvent::Reveal(id, how) = event {
                    this.reveal = Some((*id, *how));
                    cx.notify();
                }
            }),
        ];
        Self {
            store,
            toolbar,
            list: VirtualListScrollHandle::new(),
            places: None,
            followed: None,
            reveal: None,
            glider: Rc::default(),
            most: Rc::default(),
            wheel: Rc::default(),
            bar: HoverBar::default(),
            _subscriptions: subscriptions,
        }
    }

    fn update_places(&mut self, cx: &Context<Self>) {
        let store = self.store.read(cx);
        let Some(show) = store.show.as_ref() else {
            self.places = None;
            return;
        };
        if self
            .places
            .as_ref()
            .is_none_or(|places| places.revision != show.revision || places.count != show.cues().len())
        {
            self.places = Some(Places::of(show.cues(), show.revision));
        }
    }

    /// Follows the playhead and shows the row asked for, once the list knows its height; moves a glide in progress.
    fn scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        let now = Instant::now();
        let current = -f32::from(self.list.offset().y);
        let moved = self.glider.borrow_mut().frame(current, now);
        if let Some(position) = moved {
            let x = self.list.offset().x;
            self.list.set_offset(point(x, px(-position)));
        }
        if self.glider.borrow().active() {
            window.request_animation_frame();
        }
        let store = self.store.read(cx);
        let (Some(show), Some(places)) = (store.show.as_ref(), self.places.as_ref()) else {
            return;
        };
        let playhead = store.state.playhead;
        if playhead.is_none() {
            self.followed = None;
        }
        let follow =
            playhead.filter(|&id| Some(id) != self.followed).and_then(|id| Some((id, show.position(id)?)));
        let reveal = self.reveal.and_then(|(id, how)| Some((show.position(id)?, how)));
        if follow.is_none() && reveal.is_none() {
            self.reveal = None;
            return;
        }
        let viewport = f32::from(self.list.bounds().size.height);
        if viewport <= 0.0 {
            // Not laid out yet: next frame.
            window.request_animation_frame();
            return;
        }
        let most = (places.total() - viewport).max(0.0);
        self.most.set(most);
        // Relative to where the list is heading, so a new target adds to a glide in progress.
        let heading = self.glider.borrow().target().unwrap_or(current);
        let mut target = heading;
        let mut smooth = false;
        let mut apply = |i: usize, below: f32, air: f32| {
            let top = places.tops[i] - target;
            let delta = scroll_delta(top, places.height(i), viewport, places.cover(i), below, air);
            target = (target + delta).clamp(0.0, most);
            delta
        };
        if let Some((id, at)) = follow {
            self.followed = Some(id);
            let below =
                (at + 1..=(at + FOLLOW_ROWS).min(places.count)).map(|row| places.height(row)).sum::<f32>();
            // The end row counts as one, without the room under it.
            let below = if at + FOLLOW_ROWS >= places.count { below - BOTTOM } else { below };
            // A move of no more than a row is instant (`behavior: 'smooth'` only beyond `CUE_ROW_HEIGHT`).
            smooth |= apply(at, below, 0.0).abs() > CUE_ROW;
        }
        if let Some((at, how)) = reveal {
            apply(at, REVEAL_BELOW, REVEAL_AIR);
            smooth |= how == Scroll::Smooth;
        }
        self.reveal = None;
        if target == heading {
            return;
        }
        if smooth {
            self.glider.borrow_mut().glide_to(current, target, now, duration_for(target - current));
            window.request_animation_frame();
        } else {
            self.glider.borrow_mut().cancel();
            self.list.set_offset(point(self.list.offset().x, px(-target)));
        }
    }

    fn row(&self, i: usize, window: &mut Window, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let (Some(show), Some(places)) = (store.show.as_ref(), self.places.as_ref()) else {
            return div().into_any_element();
        };
        let editing = show.mode() == Mode::Edit;
        let list = show.cues();
        let head = store.state.playhead.and_then(|id| show.position(id)).unwrap_or(list.len());
        if i >= list.len() {
            return div().w_full().pb(px(BOTTOM)).child(rows::end_row(head >= list.len())).into_any_element();
        }
        let now = rows::Context {
            show,
            state: &store.state,
            editing,
            head,
            selection: &store.selection,
            relations: &places.relations,
        };
        if is_scene(&list[i]) {
            let look = SceneLook::of(i, &now);
            rows::scene_row(ElementId::named_usize("cue", i), &look, editing, 0.0, &self.store, window)
                .into_any_element()
        } else {
            rows::cue_row(i, &CueLook::of(i, &now), editing, &self.store).into_any_element()
        }
    }

    /// The scene marker stuck over the top, if one is.
    fn stuck_scene(&self, window: &mut Window, cx: &Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let (show, places) = (store.show.as_ref()?, self.places.as_ref()?);
        let (scene, at, cut) = places.stuck(-f32::from(self.list.offset().y))?;
        let list = show.cues();
        let now = rows::Context {
            show,
            state: &store.state,
            editing: show.mode() == Mode::Edit,
            head: store.state.playhead.and_then(|id| show.position(id)).unwrap_or(list.len()),
            selection: &store.selection,
            relations: &places.relations,
        };
        let look = SceneLook::of(scene, &now);
        let row = rows::scene_row("stuck-scene".into(), &look, now.editing, cut, &self.store, window);
        Some(div().absolute().left_0().right_0().top(px(at)).child(row).into_any_element())
    }

    /// The mouse wheel, taken before the list scrolls (capture phase) where it would scroll the list: in the
    /// selection and playhead modes a step per notch; scrolling, a notch glides (`NOTCH` px, as the browser's smooth
    /// scrolling does), a touchpad's pixels go straight through and end a glide.
    fn wheel_modes(&self) -> impl IntoElement {
        let store = self.store.clone();
        let pending = self.wheel.clone();
        let glider = self.glider.clone();
        let most = self.most.clone();
        let list = self.list.clone();
        canvas(
            // Its own hitbox, so the wheel is left alone where a dialog or popover covers the list.
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                let store = store.clone();
                let pending = pending.clone();
                let glider = glider.clone();
                let most = most.clone();
                let list = list.clone();
                let view = window.current_view();
                window.on_mouse_event(move |e: &ScrollEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                        return;
                    }
                    let wheel = store
                        .read(cx)
                        .show
                        .as_ref()
                        .map_or(WheelMode::Scroll, |show| show.view.settings.wheel);
                    let delta = match e.delta {
                        ScrollDelta::Pixels(delta) => -f32::from(delta.y),
                        ScrollDelta::Lines(delta) => -delta.y.signum() * WHEEL_STEP,
                    };
                    if delta == 0.0 {
                        return;
                    }
                    if wheel == WheelMode::Scroll || e.modifiers.control {
                        match e.delta {
                            ScrollDelta::Lines(lines) => {
                                cx.stop_propagation();
                                let current = -f32::from(list.offset().y);
                                let mut glider = glider.borrow_mut();
                                let heading = glider.target().unwrap_or(current);
                                // One notch is one step, however many lines the platform reports for it (X11: three).
                                let target = (heading - lines.y.signum() * NOTCH).clamp(0.0, most.get());
                                glider.glide_to(current, target, Instant::now(), WHEEL_GLIDE);
                                cx.notify(view);
                            }
                            ScrollDelta::Pixels(_) => glider.borrow_mut().cancel(),
                        }
                        return;
                    }
                    cx.stop_propagation();
                    let travel = pending.get() + delta;
                    if travel.abs() < WHEEL_STEP {
                        pending.set(travel);
                        return;
                    }
                    pending.set(0.0);
                    let step = travel.signum() as i32;
                    store.update(cx, |store, cx| {
                        if wheel == WheelMode::Playhead {
                            store.act(if step > 0 { Action::PlayheadNext } else { Action::PlayheadPrev });
                        } else {
                            store.move_selection(Move::By(step), false, cx);
                        }
                    });
                });
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

impl Render for CueList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.update_places(cx);
        self.scroll(window, cx);
        let store = self.store.read(cx);
        let editing = store.show.as_ref().is_some_and(|show| show.mode() == Mode::Edit);
        let linked = store.selection_mode() == SelectionMode::Linked;
        let empty = store.show.as_ref().is_none_or(|show| show.cues().is_empty());
        let frame = PanelFrame::new(PanelId::Cues.title()).panel(PanelId::Cues).actions(self.toolbar.clone());
        let header = rows::header(window);
        // The context menu, in edit mode only, over the header, the rows and the empty list.
        let menu_store = self.store.clone();
        let area = context_menu("cue-menu", move |menu, _, cx| menu::cue_menu(menu, &menu_store, cx))
            .enabled(editing)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(header);
        if empty {
            return frame.child(area.child(rows::empty(editing))).into_any_element();
        }
        let sizes = self.places.as_ref().map(|places| places.sizes.clone()).unwrap_or_default();
        let list = v_virtual_list(cx.entity(), "cues", sizes, |this, range, window, cx| {
            range.map(|i| this.row(i, window, cx)).collect::<Vec<_>>()
        })
        .track_scroll(&self.list)
        .size_full();
        let stuck = self.stuck_scene(window, cx);
        let store = self.store.clone();
        let rows = div()
            .id("cue-rows")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(list)
            .children(stuck)
            .child(self.wheel_modes())
            .children(self.bar.scrollbar(&self.list, Instant::now()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.bar.hover(*hovered, cx)))
            // In the capture phase: the rows and the scrollbar take their own presses.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.bar.press(true, cx)))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.bar.press(false, cx)))
            // Beside the rows (they stop their clicks): the selection is cleared.
            .on_click(move |_, _, cx| {
                if !linked {
                    store.update(cx, |store, cx| store.select(None, cx));
                }
            });
        frame.child(area.child(rows)).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{AppContext, TestAppContext};
    use jq_backend::channel::Backend;
    use jq_show::{Cue, CueKind, GroupCue, SceneCue, Show, WaitCue};

    use super::grid::Col;
    use super::*;
    use crate::model::{Active, ShowModel, View};

    fn cue(number: &str, title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 5.0 }));
        cue.number = number.to_owned();
        cue.title = title.to_owned();
        cue
    }

    fn scene(title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Scene(SceneCue::default()));
        cue.title = title.to_owned();
        cue
    }

    #[test]
    fn rows_scroll_into_view_clear_of_the_stuck_marker() {
        // In view: nothing to do.
        assert_eq!(scroll_delta(100.0, 48.0, 400.0, 0.0, 0.0, 0.0), 0.0);
        // Under the stuck scene marker: up by what it covers, and the air.
        assert_eq!(scroll_delta(10.0, 48.0, 400.0, 32.0, 12.0, 4.0), -26.0);
        // Below: down, with the room under it.
        assert_eq!(scroll_delta(380.0, 48.0, 400.0, 0.0, 12.0, 0.0), 40.0);
        // Too low a list for the room: the row alone.
        assert_eq!(scroll_delta(380.0, 48.0, 50.0, 0.0, 12.0, 0.0), 378.0);
    }

    #[test]
    fn the_scene_marker_above_sticks_until_the_next_pushes_it_out() {
        let list = vec![scene("A"), cue("1", "One"), cue("2", "Two"), scene("B"), cue("3", "Three")];
        let places = Places::of(&list, 0);
        assert_eq!(places.tops, [0.0, 32.0, 80.0, 128.0, 160.0, 208.0]);
        // At the top: in its place.
        assert_eq!(places.stuck(0.0), None);
        // Scrolled a bit: A stays at the top, its chain line drawn back.
        assert_eq!(places.stuck(10.0).map(|(scene, at, _)| (scene, at)), Some((0, 0.0)));
        // B comes up and pushes A out.
        assert_eq!(places.stuck(110.0).map(|(scene, at, _)| (scene, at)), Some((0, -14.0)));
        // B itself sticks then.
        assert_eq!(places.stuck(130.0).map(|(scene, at, _)| (scene, at)), Some((3, 0.0)));
        // A cue row is covered by the marker above it, a marker by nothing.
        assert_eq!((places.cover(1), places.cover(0), places.cover(3)), (SCENE_ROW, 0.0, 0.0));
    }

    fn store_with(cues: Vec<Cue>, cx: &mut TestAppContext) -> Entity<Store> {
        let show = Show { cues, ..Show::default() };
        let view = View { name: "Show".into(), show, ..View::default() };
        let (tx, rx) = std::sync::mpsc::channel();
        // The show thread's end of the channel stays open for the test.
        std::mem::forget(rx);
        cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))))
    }

    /// Every column starts and ends where the header's does, also in the playhead's row, a running cue's, a group's
    /// and a scene marker's (whose heading spans five). Text has no width in the headless test platform, so this
    /// checks the structure (columns, widths, gaps), not how long content would push columns (that is what
    /// `flex_none`/`min_w_0` in `cell` are for). A group is one row: the list shows the main list only.
    #[gpui_kit::test]
    fn the_columns_line_up_with_the_header(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
        let cues = vec![
            cue("1", "Short"),
            cue("6.6.3", &"A very long title that has to be cut off ".repeat(8)),
            cue("12", "Running"),
            group,
            scene("Act two"),
        ];
        let (playhead, running) = (cues[1].id, cues[2].id);
        let store = store_with(cues, cx);
        store.update(cx, |store, _| {
            store.state.playhead = Some(playhead);
            store.state.active = vec![Active {
                cue: running,
                elapsed: 12.3,
                remaining: Some(4.5),
                progress: 0.7,
                ..Active::default()
            }];
        });
        let window = cx.add_window(|window, cx| CueList::new(store, window, cx));
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            let header: Vec<_> = Col::ALL
                .iter()
                .map(|col| window.within("header").find(("col", col.index())).bounds())
                .collect();
            assert!(
                header[Col::Title.index()].size.width > px(100.0),
                "the title takes the room left: {header:?}"
            );
            for i in 0..4usize {
                for col in Col::ALL {
                    let bounds = window.within(("cue", i)).find(("col", col.index())).bounds();
                    let expected = header[col.index()];
                    assert_eq!(
                        (bounds.left(), bounds.right()),
                        (expected.left(), expected.right()),
                        "row {i}, {col:?}"
                    );
                }
            }
            assert!(window.try_find(("cue", 5usize)).is_none(), "the group's cue is no row of its own");
            let mark = window.within(("cue", 4usize)).find(("col", Col::Mark.index())).bounds();
            assert_eq!(mark.left(), header[Col::Mark.index()].left(), "the scene marker's icon");
            assert!(window.try_find("end").is_some());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn clicks_select_and_a_double_click_moves_the_playhead(cx: &mut TestAppContext) {
        crate::theme::init_test(cx);
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let show = Show { cues, ..Show::default() };
        let mut view = View { name: "Show".into(), show, ..View::default() };
        view.settings.show_mode = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| CueList::new(store, window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 0usize), cx);
            window.click_with_modifiers(("cue", 2usize), gpui_kit::Modifiers::shift(), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), ids);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::control(), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[2]]);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.double_click(("cue", 1usize), cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[1]]);
        let actions: Vec<_> = rx
            .try_iter()
            .filter_map(|request| match request {
                jq_backend::backend::Request::Action(action) => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(actions, [Action::SetPlayhead(ids[1])]);
    }

    /// A list in edit mode (`show_mode` off) with the requests it sends.
    fn editing(
        cues: Vec<Cue>,
        cx: &mut TestAppContext,
    ) -> (
        Entity<Store>,
        gpui_kit::WindowHandle<CueList>,
        std::sync::mpsc::Receiver<jq_backend::backend::Request>,
    ) {
        crate::theme::init_test(cx);
        cx.update(|cx| cx.set_reduce_motion(true));
        let show = Show { cues, ..Show::default() };
        let mut view = View { name: "Show".into(), show, ..View::default() };
        view.settings.show_mode = false;
        let (tx, rx) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(Backend::new(tx), Some(ShowModel::new(view))));
        let window = cx.add_window({
            let store = store.clone();
            |window, cx| CueList::new(store, window, cx)
        });
        (store, window, rx)
    }

    /// A right click on a cue outside the selection selects it and opens the menu at the pointer's right; on one
    /// inside the selection it keeps the selection. A choice runs its command and closes the menu.
    #[gpui_kit::test]
    fn a_right_click_opens_the_cue_menu_for_the_cue_under_the_pointer(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two"), cue("3", "Three")];
        let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
        let (store, window, rx) = editing(cues, cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("cue", 0usize), cx);
            window.click_with_modifiers(("cue", 1usize), gpui_kit::Modifiers::shift(), cx);
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[0], ids[1]], "kept");
        cx.update_window(window.into(), |_, window, cx| {
            window.right_click(("cue", 2usize), cx);
            window.render_frame(cx);
            window.render_frame(cx);
            let row = window.find(("cue", 2usize)).bounds();
            let menu = window.find("menu").bounds();
            assert_eq!(menu.left(), row.center().x + px(2.0), "at the pointer's right: {menu:?}");
            assert_eq!(menu.top(), row.center().y, "level with the pointer: {menu:?}");
        })
        .unwrap();
        assert_eq!(store.read_with(cx, |store, _| store.selected()), [ids[2]], "the cue under the pointer");
        // Above, below, a separator, then Copy (a wait cue has no entries of its own).
        cx.update_window(window.into(), |_, window, cx| {
            window.click(("menu-item", 3usize), cx);
        })
        .unwrap();
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none(), "closed by the choice");
        })
        .unwrap();
        let picked = ids[2];
        let copied = rx.try_iter().any(|request| match request {
            jq_backend::backend::Request::Edit(op, _) => {
                matches!(*op, jq_backend::session::EditOp::Copy { ref ids } if ids == &[picked])
            }
            _ => false,
        });
        assert!(copied, "Copy copies the cue right-clicked");
    }

    /// In show mode a right click neither opens a menu nor changes the selection.
    #[gpui_kit::test]
    fn no_cue_menu_in_show_mode(cx: &mut TestAppContext) {
        let cues = vec![cue("1", "One"), cue("2", "Two")];
        let (store, window, _rx) = editing(cues, cx);
        store.update(cx, |store, _| {
            if let Some(show) = store.show.as_mut() {
                show.view.settings.show_mode = true;
            }
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 1usize), cx);
            window.render_frame(cx);
            assert!(window.try_find("menu").is_none());
        })
        .unwrap();
        assert!(store.read_with(cx, |store, _| store.selected()).is_empty());
    }

    /// The type's own entries come first for one selected cue: a group's "Edit group" opens its dialog.
    #[gpui_kit::test]
    fn a_groups_menu_edits_it(cx: &mut TestAppContext) {
        let group =
            Cue::new(CueKind::Group(GroupCue { cues: vec![cue("9", "Inner")], ..GroupCue::default() }));
        let id = group.id;
        let (store, window, _rx) = editing(vec![group], cx);
        let opened = Rc::new(Cell::new(None));
        let _watch = cx.update(|cx| {
            let opened = opened.clone();
            cx.subscribe(&store, move |_, event, _| {
                if let StoreEvent::OpenDialog(kind) = event {
                    opened.set(Some(*kind));
                }
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.right_click(("cue", 0usize), cx);
            window.render_frame(cx);
            window.click(("menu-item", 0usize), cx);
        })
        .unwrap();
        assert_eq!(opened.take(), Some(crate::dialogs::DialogKind::Group(id)));
    }

    #[test]
    fn the_count_leaves_out_scene_markers() {
        let list = vec![scene("A"), cue("1", "One"), cue("2", "Two")];
        assert_eq!(
            toolbar::count_text(&list),
            format!(
                "{} {}",
                crate::i18n::t!("status.cues", count = 2),
                crate::i18n::t!("toolbar.in_scenes", count = 1)
            )
        );
        assert_eq!(toolbar::count_text(&list[1..]), crate::i18n::t!("status.cues", count = 2));
    }
}
