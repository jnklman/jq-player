//! The main view's panels, placed by the layout of the current mode. Every panel's view lives as long as the window, so
//! a panel keeps its state (its scroll position, say) when the layout changes.
//!
//! The panes of a split are sized by [`crate::panes`] and can always be resized by the dividers between them, with the
//! pointer or, reached with Tab, the arrow keys, Home and End. While the layout is being edited (switched in the layout
//! menu, [`set_editing`], independent of the show mode), a panel is moved by dragging its title: onto another panel
//! near an edge places it on that side, its middle swaps the two; onto the margin of the workspace docks it along that
//! whole edge. What is shown over the panels meanwhile (the drop preview, the panel's name at the pointer, the hint
//! with "Done") is [`Workspace::overlay`], which the main view draws over everything but its dialogs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::transition;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, Bounds, Context, CursorStyle, DispatchPhase, ElementId, Entity, FocusHandle,
    FontWeight, Global, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Rgba, Role, Subscription, Window, anchored, canvas, div, point, px, rgb, size,
};

use crate::i18n::t;
use crate::layout::{DOCK_SIZE, Direction, DropZone, Edge, Mode, Node, docked, moved};
use crate::panels::PanelId;
use crate::panes::{FitHeights, HANDLE, KEY_STEP, adjusted, min_shares, min_size, room, validated};
use crate::store::Store;
use crate::theme::{StyleExt, alpha, color, radius, shadow, space, text};
use crate::widgets::{colour_transition, eased, keyboard_input, primary};

/// Pointer travel (px) before a press on a title counts as a drag.
const THRESHOLD: f32 = 6.0;
/// How far (px) the edge zones reach from the margin into the panels.
const EDGE_REACH: f32 = 12.0;
/// The key context of a divider: reached with Tab, it keeps the arrow keys, Home and End.
pub const DIVIDER_CONTEXT: &str = "Divider";

/// How a press on a title starts moving its panel.
type StartMove = Rc<dyn Fn(PanelId, Point<Pixels>, &mut Window, &mut App)>;

/// What the panels' frames need of the workspace: whether the layout is being edited, how a title starts moving its
/// panel, and the heights the panels that keep their content's height reported. Absent outside the main window (tests,
/// a panel drawn elsewhere): nothing is movable.
#[derive(Default)]
pub struct Arrange {
    editing: bool,
    fit: FitHeights,
    start: Option<StartMove>,
}

impl Global for Arrange {}

/// Whether the layout is being edited (not saved).
pub fn editing(cx: &App) -> bool {
    cx.try_global::<Arrange>().is_some_and(|arrange| arrange.editing)
}

/// Switches editing the layout on or off (the layout menu, "Done").
pub fn set_editing(on: bool, cx: &mut App) {
    cx.default_global::<Arrange>().editing = on;
    cx.refresh_windows();
}

/// Whether a panel's title moves the panel now.
pub fn movable(cx: &App) -> bool {
    cx.try_global::<Arrange>().is_some_and(|arrange| arrange.editing && arrange.start.is_some())
}

/// A press on panel `id`'s title at `at`: a drag once the pointer travels.
pub fn start_move(id: PanelId, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    if let Some(start) = cx.try_global::<Arrange>().and_then(|arrange| arrange.start.clone()) {
        start(id, at, window, cx);
    }
}

/// A panel that keeps its content's height reports it (title row and border included); the layout gives it that much.
pub fn report_fit(id: PanelId, height: f32, cx: &mut App) {
    let known = cx.try_global::<Arrange>().and_then(|arrange| arrange.fit.get(&id).copied());
    // Changing the global draws the workspace again (it observes it); reading it does not. The tolerance is for
    // rounding errors only, less than a device pixel at any display scale: one too few and the panel scrolls.
    if known.is_none_or(|known| (known - height).abs() > 0.1) {
        cx.default_global::<Arrange>().fit.insert(id, height);
    }
}

/// The natural height panel `id` last reported.
#[cfg(test)]
pub fn reported_fit(id: PanelId, cx: &App) -> Option<f32> {
    cx.try_global::<Arrange>()?.fit.get(&id).copied()
}

/// Where a dragged panel would land, and the box it is shown over.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    Panel { target: PanelId, zone: DropZone, rect: Bounds<Pixels> },
    Edge { edge: Edge, rect: Bounds<Pixels> },
}

/// Where the parts of the workspace were drawn last.
#[derive(Default)]
struct Rects {
    /// The workspace with its margin.
    outer: Bounds<Pixels>,
    /// The panels inside the margin.
    area: Bounds<Pixels>,
    panels: HashMap<PanelId, Bounds<Pixels>>,
    /// Each split by its path, with the direction it ran.
    splits: HashMap<(Vec<usize>, Direction), Bounds<Pixels>>,
    /// A split was drawn at a new size: drawn again with the least shares for it.
    refresh: bool,
}

/// A press on a title, becoming a drag of the panel.
struct Moving {
    panel: PanelId,
    from: Point<Pixels>,
    at: Point<Pixels>,
    started: bool,
    drop: Option<Drop>,
}

/// A divider being dragged.
struct Resizing {
    path: Vec<usize>,
    /// The divider after this pane.
    handle: usize,
    direction: Direction,
    /// The shares and least shares when the drag started.
    start: Vec<f64>,
    mins: Vec<f64>,
    /// Where the pointer started along the split, and the room its panes share (px).
    from: f32,
    room: f32,
}

enum Gesture {
    Move(Moving),
    Resize(Resizing),
}

/// How a split's panes are sized this frame.
struct Sizing {
    /// The shares shown.
    shares: Vec<f64>,
    mins: Vec<f64>,
    /// What each pane needs (px), given as its least size where the split has room for all of it.
    needs: Option<Vec<f32>>,
    /// The split's length (px) as last drawn.
    size: Option<f32>,
}

fn along(point: Point<Pixels>, direction: Direction) -> f32 {
    match direction {
        Direction::Horizontal => f32::from(point.x),
        Direction::Vertical => f32::from(point.y),
    }
}

fn length(bounds: Bounds<Pixels>, direction: Direction) -> f32 {
    match direction {
        Direction::Horizontal => f32::from(bounds.size.width),
        Direction::Vertical => f32::from(bounds.size.height),
    }
}

/// The sizing of a split `size` px long (unknown before it is first drawn).
fn sizing(
    children: &[Node],
    sizes: &[f64],
    direction: Direction,
    size: Option<f32>,
    fit: &FitHeights,
) -> Sizing {
    let mins = size.map_or_else(
        || vec![crate::panes::MIN_SHARE; children.len()],
        |size| min_shares(children, direction, size, fit),
    );
    let shares = validated(sizes, &mins);
    let needs: Vec<f32> = children.iter().map(|child| min_size(child, direction, fit)).collect();
    // Where all of it fits, each pane gets at least what it needs within this frame already, so a window being
    // resized does not show the shares of the last frame's size.
    let fits = size.is_none_or(|size| needs.iter().sum::<f32>() <= room(size, children.len()));
    Sizing { shares, mins, needs: fits.then_some(needs), size }
}

/// The nearest of the given edges and its distance.
fn nearest(distances: [(Edge, f32); 4]) -> (Edge, f32) {
    distances
        .into_iter()
        .fold((Edge::Left, f32::INFINITY), |best, next| if next.1 < best.1 { next } else { best })
}

/// Where panel `dragged` would land with the pointer at `at`: near the margin of the workspace (`outer`,
/// with the panels in `area`) docked at that edge; on another panel in its outer third beside it on the nearest
/// side, else in its place.
pub fn aim(
    at: Point<Pixels>,
    dragged: PanelId,
    outer: Bounds<Pixels>,
    area: Bounds<Pixels>,
    panels: &HashMap<PanelId, Bounds<Pixels>>,
) -> Option<Drop> {
    if outer.contains(&at) {
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        let (edge, distance) = nearest([
            (Edge::Left, x - f32::from(area.left())),
            (Edge::Right, f32::from(area.right()) - x),
            (Edge::Top, y - f32::from(area.top())),
            (Edge::Bottom, f32::from(area.bottom()) - y),
        ]);
        if distance < EDGE_REACH {
            return Some(Drop::Edge { edge, rect: area });
        }
    }
    let (&target, &rect) = panels.iter().find(|(_, rect)| rect.contains(&at))?;
    if target == dragged {
        return None;
    }
    let fx = f32::from(at.x - rect.left()) / f32::from(rect.size.width);
    let fy = f32::from(at.y - rect.top()) / f32::from(rect.size.height);
    // The nearest edge within the outer third, else the middle.
    let (edge, distance) =
        nearest([(Edge::Left, fx), (Edge::Right, 1.0 - fx), (Edge::Top, fy), (Edge::Bottom, 1.0 - fy)]);
    let zone = if distance < 1.0 / 3.0 { DropZone::Edge(edge) } else { DropZone::Center };
    Some(Drop::Panel { target, zone, rect })
}

/// The part of `rect` the dragged panel would take: `share` of it at `edge`, all of it in the middle.
pub fn preview(rect: Bounds<Pixels>, edge: Option<Edge>, share: f32) -> Bounds<Pixels> {
    let Bounds { origin, size: whole } = rect;
    let (width, height) = (whole.width * share, whole.height * share);
    match edge {
        None => rect,
        Some(Edge::Left) => Bounds { origin, size: size(width, whole.height) },
        Some(Edge::Right) => Bounds {
            origin: point(origin.x + whole.width - width, origin.y),
            size: size(width, whole.height),
        },
        Some(Edge::Top) => Bounds { origin, size: size(whole.width, height) },
        Some(Edge::Bottom) => Bounds {
            origin: point(origin.x, origin.y + whole.height - height),
            size: size(whole.width, height),
        },
    }
}

/// The box a drop is previewed in.
fn drop_box(drop: Drop) -> Bounds<Pixels> {
    match drop {
        Drop::Panel { zone: DropZone::Center, rect, .. } => preview(rect, None, 1.0),
        Drop::Panel { zone: DropZone::Edge(edge), rect, .. } => preview(rect, Some(edge), 0.5),
        Drop::Edge { edge, rect } => preview(rect, Some(edge), DOCK_SIZE as f32 / 100.0),
    }
}

pub struct Workspace {
    store: Entity<Store>,
    panels: HashMap<PanelId, AnyView>,
    rects: Rc<RefCell<Rects>>,
    /// The dividers' focus handles, by split path and the pane before them.
    dividers: HashMap<(Vec<usize>, usize), FocusHandle>,
    gesture: Option<Gesture>,
    /// The mode whose layout is shown; none without a show.
    mode: Option<Mode>,
    /// The divider under the pointer.
    hovered: Option<(Vec<usize>, usize)>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let panels =
            PanelId::ALL.into_iter().map(|id| (id, crate::panels::view(id, &store, window, cx))).collect();
        let this = cx.entity().downgrade();
        cx.default_global::<Arrange>().start = Some(Rc::new(move |id, at, _, cx| {
            let _ = this.update(cx, |this, cx| this.press_title(id, at, cx));
        }));
        let subscriptions = vec![
            cx.observe(&store, |this, store, cx| {
                let mode = store.read(cx).show.as_ref().map(|show| show.mode());
                if this.mode != mode {
                    this.mode = mode;
                    // The other mode has a layout of its own, where what is dragged may not be or be elsewhere.
                    this.gesture = None;
                }
                cx.notify();
            }),
            cx.observe_global::<Arrange>(|_, cx| cx.notify()),
            // The window lost the focus (Alt+Tab): no release comes, so the drag ends here, dropping nothing.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() && this.gesture.take().is_some() {
                    cx.notify();
                }
            }),
        ];
        Self {
            mode: store.read(cx).show.as_ref().map(|show| show.mode()),
            store,
            panels,
            rects: Rc::default(),
            dividers: HashMap::new(),
            gesture: None,
            hovered: None,
            _subscriptions: subscriptions,
        }
    }

    fn press_title(&mut self, panel: PanelId, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !editing(cx) {
            return;
        }
        self.gesture = Some(Gesture::Move(Moving { panel, from: at, at, started: false, drop: None }));
        cx.notify();
    }

    fn fit(cx: &App) -> FitHeights {
        cx.try_global::<Arrange>().map(|arrange| arrange.fit.clone()).unwrap_or_default()
    }

    /// The sizing of the split at `path` as it is drawn now.
    fn sizing_at(&self, path: &[usize], cx: &App) -> Option<(Direction, Sizing)> {
        let root = &self.store.read(cx).layout.root;
        let Some(Node::Split { direction, children, sizes }) = root.split_at(path) else {
            return None;
        };
        let size =
            self.rects.borrow().splits.get(&(path.to_vec(), *direction)).map(|b| length(*b, *direction));
        Some((*direction, sizing(children, sizes, *direction, size, &Self::fit(cx))))
    }

    fn press_divider(&mut self, path: Vec<usize>, handle: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((direction, sizing)) = self.sizing_at(&path, cx) else {
            return;
        };
        let Some(size) = sizing.size else {
            return;
        };
        let room = room(size, sizing.shares.len());
        if room <= 0.0 {
            return;
        }
        self.gesture = Some(Gesture::Resize(Resizing {
            path,
            handle,
            direction,
            start: sizing.shares,
            mins: sizing.mins,
            from: along(at, direction),
            room,
        }));
        cx.notify();
    }

    /// The arrow keys move a divider reached with Tab by [`KEY_STEP`] (with Shift all the way), Home and End all the
    /// way to one side.
    fn divider_key(
        &mut self,
        path: &[usize],
        handle: usize,
        e: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((direction, sizing)) = self.sizing_at(path, cx) else {
            return;
        };
        let keys = &e.keystroke;
        let step = if keys.modifiers.shift { 100.0 } else { KEY_STEP };
        let delta = match (keys.key.as_str(), direction) {
            ("left", Direction::Horizontal) | ("up", Direction::Vertical) => -step,
            ("right", Direction::Horizontal) | ("down", Direction::Vertical) => step,
            ("home", _) => -100.0,
            ("end", _) => 100.0,
            _ => return,
        };
        window.prevent_default();
        cx.stop_propagation();
        let sizes = adjusted(&sizing.shares, &sizing.mins, handle, delta);
        let path = path.to_vec();
        self.store.update(cx, |store, cx| store.resize_layout(&path, sizes, cx));
    }

    fn pointer_moved(&mut self, at: Point<Pixels>, pressed: bool, cx: &mut Context<Self>) {
        // Let go where the window did not hear it: nothing is dropped.
        if !pressed {
            self.gesture = None;
            cx.notify();
            return;
        }
        match &mut self.gesture {
            Some(Gesture::Move(moving)) => {
                let travelled = (at - moving.from).magnitude();
                if !moving.started && travelled < f64::from(THRESHOLD) {
                    return;
                }
                moving.started = true;
                moving.at = at;
                let rects = self.rects.borrow();
                moving.drop = aim(at, moving.panel, rects.outer, rects.area, &rects.panels);
                cx.notify();
            }
            Some(Gesture::Resize(resizing)) => {
                let delta =
                    f64::from((along(at, resizing.direction) - resizing.from) / resizing.room * 100.0);
                let sizes = adjusted(&resizing.start, &resizing.mins, resizing.handle, delta);
                let path = resizing.path.clone();
                self.store.update(cx, |store, cx| store.resize_layout(&path, sizes, cx));
            }
            None => {}
        }
    }

    fn released(&mut self, cx: &mut Context<Self>) {
        if let Some(Gesture::Move(Moving { panel, started: true, drop: Some(drop), .. })) =
            self.gesture.take()
        {
            self.store.update(cx, |store, cx| {
                store.change_layout(
                    |layout| {
                        let root = match drop {
                            Drop::Panel { target, zone, .. } => moved(&layout.root, panel, target, zone),
                            Drop::Edge { edge, .. } => docked(&layout.root, panel, edge),
                        };
                        let changed = root != layout.root;
                        layout.root = root;
                        changed
                    },
                    cx,
                )
            });
        }
        cx.notify();
    }

    /// A canvas that keeps where `place` was drawn.
    fn measure(
        rects: &Rc<RefCell<Rects>>,
        place: impl Fn(&mut Rects, Bounds<Pixels>) + 'static,
    ) -> impl IntoElement {
        let rects = rects.clone();
        canvas(move |bounds, _, _| place(&mut rects.borrow_mut(), bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    fn node(
        &self,
        node: &Node,
        path: &mut Vec<usize>,
        fit: &FitHeights,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Panel(id) => {
                let id = *id;
                div()
                    .relative()
                    .size_full()
                    .flex()
                    .flex_col()
                    .children(self.panels.get(&id).cloned())
                    .child(Self::measure(&self.rects, move |rects, bounds| {
                        rects.panels.insert(id, bounds);
                    }))
                    .into_any_element()
            }
            Node::Split { direction, children, sizes } => {
                let direction = *direction;
                let key = (path.clone(), direction);
                let size = self.rects.borrow().splits.get(&key).map(|bounds| length(*bounds, direction));
                let sizing = sizing(children, sizes, direction, size, fit);
                let split = match direction {
                    Direction::Horizontal => div().flex().flex_row(),
                    Direction::Vertical => div().flex().flex_col(),
                };
                let mut split = split.relative().size_full().min_h_0().min_w_0();
                for (i, child) in children.iter().enumerate() {
                    if i > 0 {
                        split = split.child(self.divider(path, i - 1, direction, window, cx));
                    }
                    let pane = div().flex().flex_col().min_h_0().min_w_0();
                    // Before the split is first drawn its least shares are not known: a pane stored at 0 % keeps
                    // its content's size meanwhile.
                    let pane = if size.is_none() && sizes.get(i).is_some_and(|size| *size <= 0.0) {
                        pane.flex_none()
                    } else {
                        let mut pane = pane.flex_basis(px(0.0));
                        pane.style().flex_grow = Some(sizing.shares[i] as f32);
                        pane.style().flex_shrink = Some(1.0);
                        pane
                    };
                    let need = sizing.needs.as_ref().map_or(0.0, |needs| needs[i]);
                    let pane = pane.when(need > 0.0, |pane| match direction {
                        Direction::Horizontal => pane.min_w(px(need)),
                        Direction::Vertical => pane.min_h(px(need)),
                    });
                    path.push(i);
                    split = split.child(pane.child(self.node(child, path, fit, window, cx)));
                    path.pop();
                }
                // A new size changes the least shares: drawn again with them.
                split
                    .child(Self::measure(&self.rects, move |rects, bounds| {
                        let before = rects.splits.insert(key.clone(), bounds);
                        if before.is_none_or(|before| {
                            (length(before, direction) - length(bounds, direction)).abs() > 0.5
                        }) {
                            rects.refresh = true;
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    /// The divider after pane `handle` of the split at `path`: 16 px across with a 2 px line along its middle, 8 px
    /// short of its ends, `line_strong` while hovered, the ring colour while focused from the keyboard, primary while
    /// dragged, fading between them.
    fn divider(
        &self,
        path: &[usize],
        handle: usize,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self.dividers.get(&(path.to_vec(), handle)).cloned().unwrap_or_else(|| cx.focus_handle());
        let name =
            format!("divider-{}-{handle}", path.iter().map(usize::to_string).collect::<Vec<_>>().join("."));
        let key = (path.to_vec(), handle);
        let dragged =
            matches!(&self.gesture, Some(Gesture::Resize(r)) if r.path == path && r.handle == handle);
        let focused = focus.is_focused(window) && keyboard_input(cx);
        let hovered = self.hovered.as_ref() == Some(&key);
        let target: Rgba = match (dragged, focused, hovered) {
            (true, _, _) => rgb(color::PRIMARY),
            (false, true, _) => rgb(color::RING),
            (false, false, true) => rgb(color::LINE_STRONG),
            // Transparent: the colour fades in and out.
            _ => Rgba { a: 0.0, ..rgb(color::LINE_STRONG) },
        };
        let id = ElementId::Name(name.into());
        let shown = colour_transition(id.clone(), target, window, cx);
        let line = div()
            .absolute()
            .rounded(radius::FULL)
            .map(|line| match direction {
                Direction::Horizontal => line.top(space(2.0)).bottom(space(2.0)).left(px(7.0)).w(px(2.0)),
                Direction::Vertical => line.left(space(2.0)).right(space(2.0)).top(px(7.0)).h(px(2.0)),
            })
            .bg(shown);
        let press_path = path.to_vec();
        let key_path = path.to_vec();
        div()
            .id(id)
            .track_focus(&focus.tab_stop(true))
            .key_context(DIVIDER_CONTEXT)
            .role(Role::Splitter)
            .touch_drag()
            .aria_label(t!("layout.divider"))
            .relative()
            .flex_none()
            .map(|this| match direction {
                Direction::Horizontal => this.w(px(HANDLE)).h_full().cursor(CursorStyle::ResizeColumn),
                Direction::Vertical => this.h(px(HANDLE)).w_full().cursor(CursorStyle::ResizeRow),
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.press_divider(press_path.clone(), handle, e.position, cx);
                }),
            )
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                this.divider_key(&key_path, handle, e, window, cx)
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(key.clone());
                } else if this.hovered.as_ref() == Some(&key) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .child(line)
            .into_any_element()
    }

    /// What is drawn over the panels: while a panel is dragged the box it would take and its name at the pointer,
    /// while the layout is edited the hint with "Done"; and while a drag runs, a cover taking the pointer (the
    /// grabbing or resizing cursor everywhere, no hover beneath) that follows it anywhere in the window.
    pub fn overlay(workspace: &Entity<Self>, window: &mut Window, cx: &mut App) -> AnyElement {
        let editing = editing(cx);
        let this = workspace.read(cx);
        let gesture = match &this.gesture {
            Some(Gesture::Move(Moving { panel, at, started, drop, .. })) => {
                Some((Some((*panel, *at, *started, *drop)), None))
            }
            Some(Gesture::Resize(Resizing { direction, .. })) => Some((None, Some(*direction))),
            None => None,
        };
        let mut layer =
            div().absolute().inset_0().flex().flex_col().justify_end().items_center().pb(space(5.0));
        if let Some((dragging, resizing)) = gesture {
            let cursor = match (dragging, resizing) {
                (Some((_, _, false, _)), _) => None,
                (Some(_), _) => Some(CursorStyle::ClosedHand),
                (None, Some(Direction::Horizontal)) => Some(CursorStyle::ResizeColumn),
                _ => Some(CursorStyle::ResizeRow),
            };
            if let Some(cursor) = cursor {
                layer = layer.child(div().id("arrange-cover").absolute().inset_0().occlude().cursor(cursor));
            }
            let moving = workspace.clone();
            let releasing = workspace.clone();
            layer = layer.child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        let moving = moving.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                let pressed = e.pressed_button == Some(MouseButton::Left);
                                moving.update(cx, |this, cx| this.pointer_moved(e.position, pressed, cx));
                            }
                        });
                        let releasing = releasing.clone();
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left {
                                releasing.update(cx, |this, cx| this.released(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            );
            if let Some((panel, at, true, drop)) = dragging {
                if let Some(drop) = drop {
                    // It slides from one place to the next (100 ms).
                    let rect = drop_box(drop);
                    let mut slide = |part: &'static str, value: Pixels| {
                        transition(("drop-box", part), value, eased(Duration::from_millis(100)), window, cx)
                    };
                    let (x, y) = (slide("x", rect.origin.x), slide("y", rect.origin.y));
                    let (width, height) =
                        (slide("width", rect.size.width), slide("height", rect.size.height));
                    layer = layer.child(
                        anchored().position(point(x, y)).child(
                            div()
                                .w(width)
                                .h(height)
                                .rounded(radius::XL)
                                .border_2()
                                .border_color(rgb(color::PRIMARY))
                                .bg(alpha(color::PRIMARY, 0.15)),
                        ),
                    );
                }
                let note = match drop {
                    Some(Drop::Panel { zone: DropZone::Center, .. }) => Some(t!("layout.swap")),
                    Some(Drop::Edge { .. }) => Some(t!("layout.to_edge")),
                    _ => None,
                };
                layer = layer.child(
                    anchored().position(at + point(px(12.0), px(12.0))).child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .whitespace_nowrap()
                            .rounded(radius::LG)
                            .border_1()
                            .border_color(rgb(color::INPUT))
                            .bg(rgb(color::POPOVER))
                            .px(space(3.0))
                            .py(space(1.5))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .shadow(shadow::xxl())
                            .child(panel.title())
                            .children(note.map(|note| {
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(rgb(color::MUTED_FOREGROUND))
                                    .child(format!("· {note}"))
                            })),
                    ),
                );
            }
        }
        if editing {
            layer = layer.child(
                div()
                    .id("arrange-hint")
                    .occlude()
                    .flex()
                    .items_center()
                    .gap(space(3.0))
                    .rounded(radius::FULL)
                    .border_1()
                    .border_color(rgb(color::INPUT))
                    .bg(rgb(color::POPOVER))
                    .py(space(1.5))
                    .pr(space(1.5))
                    .pl(space(4.0))
                    .text_size(px(13.0))
                    .shadow(shadow::xxl())
                    .child(div().text_color(rgb(color::MUTED_FOREGROUND)).child(t!("layout.edit_hint")))
                    .child(
                        primary("arrange-done")
                            .min_h(space(7.0))
                            .px(space(2.5))
                            .rounded(radius::FULL)
                            .text(text::XS)
                            .accessibility_label(t!("common.done"))
                            .child(t!("common.done"))
                            .on_click(|_, _, cx| set_editing(false, cx)),
                    ),
            );
        }
        layer.into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.store.read(cx).layout.root.clone();
        let fit = Self::fit(cx);
        {
            let mut rects = self.rects.borrow_mut();
            // Refilled while drawn: a panel no longer shown has no place.
            rects.panels.clear();
            rects.refresh = false;
        }
        // The dividers keep their focus handles while the tree keeps its shape.
        let mut dividers = HashMap::new();
        collect_dividers(&root, &mut Vec::new(), &mut |key| {
            let focus = self.dividers.remove(&key).unwrap_or_else(|| cx.focus_handle());
            dividers.insert(key, focus);
        });
        self.dividers = dividers;
        let tree = self.node(&root, &mut Vec::new(), &fit, window, cx);
        let rects = self.rects.clone();
        let area = div()
            .relative()
            .size_full()
            .min_h_0()
            .child(tree)
            .child(Self::measure(&self.rects, |rects, bounds| rects.area = bounds));
        div().relative().flex_1().min_h_0().px(space(5.0)).py(space(4.0)).child(area).child(
            canvas(
                move |bounds, window, _| {
                    let mut rects = rects.borrow_mut();
                    rects.outer = bounds;
                    if rects.refresh {
                        // Asked for from outside the drawing: `Window::refresh` while drawing does nothing.
                        window.on_next_frame(|window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

/// Calls `found` with the key of every divider of the tree.
fn collect_dividers(node: &Node, path: &mut Vec<usize>, found: &mut impl FnMut((Vec<usize>, usize))) {
    if let Node::Split { children, .. } = node {
        for (i, child) in children.iter().enumerate() {
            if i > 0 {
                found((path.clone(), i - 1));
            }
            path.push(i);
            collect_dividers(child, path, found);
            path.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{TestAppContext, VisualTestContext, WindowHandle, bounds};

    use super::*;
    use crate::layout::{Placement, default_layout};
    use crate::model::{ShowModel, View};

    fn show(mode: Mode) -> Option<ShowModel> {
        let mut view = View::default();
        view.settings.show_mode = mode == Mode::Show;
        Some(ShowModel::new(view))
    }

    /// A workspace alone in its window, with a show in edit mode.
    fn open(cx: &mut TestAppContext) -> (WindowHandle<Workspace>, Entity<Store>) {
        crate::theme::init_test(cx);
        // Its queue is gone: what it sends goes nowhere.
        let (tx, _) = std::sync::mpsc::channel();
        let store = cx.new(|_| Store::new(jq_backend::channel::Backend::new(tx), show(Mode::Edit)));
        let window = cx.add_window(|window, cx| Workspace::new(store.clone(), window, cx));
        (window, store)
    }

    /// A window drawn at a new size is drawn again by itself, with the least shares for that size.
    #[gpui_kit::test]
    fn a_new_size_is_drawn_again(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let (window, _store) = open(cx);
        let frame = |cx: &mut TestAppContext| {
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.simulate_next_frame(cx)
            })
            .unwrap()
        };
        assert!((0..10).any(|_| frame(cx) == 0), "it settles");
        VisualTestContext::from_window(window.into(), cx).simulate_resize(size(px(700.0), px(500.0)));
        assert!(frame(cx) > 0, "another frame is asked for");
    }

    /// A finger drags the dividers, and the panels by their titles while the layout is edited.
    #[gpui_kit::test]
    fn dividers_and_titles_take_a_finger(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt;
        let (window, _store) = open(cx);
        // Where a finger is taken, probed every 4 px.
        let mut taken = |editing: bool| {
            cx.update(|cx| set_editing(editing, cx));
            cx.update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let (width, height) =
                    (f32::from(window.viewport_size().width), window.viewport_size().height);
                let points = (0..f32::from(height) as usize / 4)
                    .flat_map(|y| (0..width as usize / 4).map(move |x| at(x as f32 * 4.0, y as f32 * 4.0)));
                points.filter(|&point| window.takes_touch_drag(point)).count()
            })
            .unwrap()
        };
        let dividers = taken(false);
        assert!(dividers > 0);
        assert!(taken(true) > dividers);
    }

    /// Show mode switched while a panel is dragged (from the remote, say): the other mode's layout stays as it is.
    #[gpui_kit::test]
    fn switching_the_mode_ends_a_drag(cx: &mut TestAppContext) {
        let (window, store) = open(cx);
        window
            .update(cx, |workspace, _, _| {
                workspace.gesture = Some(Gesture::Move(Moving {
                    panel: PanelId::Inspector,
                    from: at(0.0, 0.0),
                    at: at(50.0, 50.0),
                    started: true,
                    drop: Some(Drop::Edge { edge: Edge::Left, rect: rect(0.0, 0.0, 100.0, 100.0) }),
                }));
            })
            .unwrap();
        store.update(cx, |store, cx| {
            store.set_show(show(Mode::Show), cx);
            cx.notify();
        });
        cx.run_until_parked();
        window.update(cx, |workspace, _, cx| workspace.released(cx)).unwrap();
        store.read_with(cx, |store, _| {
            assert_eq!(store.layout.placement(PanelId::Inspector), Placement::Hidden);
            assert_eq!(store.layout.root, default_layout(Mode::Show).root);
        });
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        bounds(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn a_dragged_panel_aims_at_a_side_of_another_or_at_its_middle() {
        let outer = rect(0.0, 0.0, 1000.0, 600.0);
        let area = rect(20.0, 16.0, 960.0, 568.0);
        let panels = HashMap::from([
            (PanelId::Cues, rect(20.0, 16.0, 600.0, 568.0)),
            (PanelId::Active, rect(636.0, 16.0, 344.0, 568.0)),
        ]);
        let drop = aim(at(300.0, 300.0), PanelId::Active, outer, area, &panels);
        assert!(
            matches!(drop, Some(Drop::Panel { target: PanelId::Cues, zone: DropZone::Center, .. })),
            "{drop:?}"
        );
        let drop = aim(at(560.0, 300.0), PanelId::Active, outer, area, &panels);
        assert!(matches!(drop, Some(Drop::Panel { zone: DropZone::Edge(Edge::Right), .. })), "{drop:?}");
        let drop = aim(at(300.0, 60.0), PanelId::Active, outer, area, &panels);
        assert!(matches!(drop, Some(Drop::Panel { zone: DropZone::Edge(Edge::Top), .. })), "{drop:?}");
        // Over itself: nowhere.
        assert_eq!(aim(at(800.0, 300.0), PanelId::Active, outer, area, &panels), None);
        // In the margin or just inside it: the workspace's edge, whichever panel is under it.
        let drop = aim(at(10.0, 300.0), PanelId::Active, outer, area, &panels);
        assert_eq!(drop, Some(Drop::Edge { edge: Edge::Left, rect: area }));
        let drop = aim(at(800.0, 590.0), PanelId::Cues, outer, area, &panels);
        assert_eq!(drop, Some(Drop::Edge { edge: Edge::Bottom, rect: area }));
        // Outside the workspace (the header): nowhere.
        assert_eq!(aim(at(300.0, -20.0), PanelId::Active, outer, area, &panels), None);
    }

    #[test]
    fn the_preview_shows_the_part_the_panel_would_take() {
        let target = rect(100.0, 100.0, 400.0, 200.0);
        let drop = Drop::Panel { target: PanelId::Cues, zone: DropZone::Edge(Edge::Right), rect: target };
        assert_eq!(drop_box(drop), rect(300.0, 100.0, 200.0, 200.0));
        let drop = Drop::Panel { target: PanelId::Cues, zone: DropZone::Center, rect: target };
        assert_eq!(drop_box(drop), target);
        let docked = drop_box(Drop::Edge { edge: Edge::Bottom, rect: target });
        assert_eq!(docked.origin, point(px(100.0), px(240.0)));
        assert!((f32::from(docked.size.height) - 60.0).abs() < 0.01, "{docked:?}");
    }

    #[test]
    fn every_divider_has_a_key() {
        let mut keys = Vec::new();
        collect_dividers(&default_layout(Mode::Edit).root, &mut Vec::new(), &mut |key| keys.push(key));
        assert_eq!(keys, [(vec![], 0), (vec![1], 0), (vec![1, 1], 0)]);
    }
}
