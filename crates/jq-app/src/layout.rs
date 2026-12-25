//! Layout of the main view: panels in nested splits, one layout for edit and one for show mode, stored with the machine
//! settings (`LocalSettings.layout`, `{ edit, show }`). Each panel is in exactly one place: the tree, `hidden` or
//! `windows`. Which panels exist is [`PanelId`].
//!
//! Panels can be switched off and on again ([`Layout::place`], the layout menu; [`Layout::toggle`], the shortcuts),
//! coming back where they were ([`Kept`]), moved onto another panel ([`moved`]) or to an edge of the workspace
//! ([`docked`]), the panes of a split resized ([`Layout::resize`]) and the layout reset; the result is stored with
//! [`stored_with`]. A panel in a window of its own ([`Detached`]) keeps where
//! the operator put the window ([`Layout::window_moved`]) and an overlay's opacity ([`Layout::set_opacity`]); the
//! windows themselves are [`crate::panel_windows`]'.

use serde_json::{Value, json};

use crate::panels::PanelId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Children side by side.
    Horizontal,
    /// Children stacked.
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Panel(PanelId),
    /// `sizes`: percentages of the split, one per child, summing to 100. A pane of 0 % is as large as its panels
    /// need (the transport in the default layout).
    Split {
        direction: Direction,
        children: Vec<Node>,
        sizes: Vec<f64>,
    },
}

/// A panel in a window of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Detached {
    pub panel: PanelId,
    /// An overlay window: see-through by `opacity` (0.05–1) until the mouse is over it.
    pub overlay: bool,
    pub opacity: f64,
    /// Where the window was (`x`, `y`, `width`, `height`), kept as stored.
    pub rect: [Option<f64>; 4],
}

/// Where a panel was beside others in the main window, so it can go back there.
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    /// At which side of `panels`, all of one sibling in its split.
    pub edge: Edge,
    pub panels: Vec<PanelId>,
    /// Its share (percent) of that split.
    pub share: f64,
}

/// Where a panel that is not in the main window was last.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub panel: PanelId,
    /// Its place in the main window: its siblings in its split, the nearest first, then those of the splits around.
    /// The first with a panel still there says where it goes.
    pub beside: Vec<Beside>,
    /// Its window, if it was in one when it was switched off.
    pub window: Option<Detached>,
}

/// Where a panel is: in the main window, in a window of its own (of a kind), or switched off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Main,
    Window,
    Overlay,
    Hidden,
}

impl Placement {
    pub const ALL: [Placement; 4] =
        [Placement::Main, Placement::Window, Placement::Overlay, Placement::Hidden];

    fn in_window(self) -> bool {
        matches!(self, Placement::Window | Placement::Overlay)
    }
}

const RECT: [&str; 4] = ["x", "y", "width", "height"];

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub root: Node,
    /// Panels the user switched off.
    pub hidden: Vec<PanelId>,
    /// Panels in windows of their own while this mode is on.
    pub windows: Vec<Detached>,
    /// Where panels that are not in the main window were.
    pub kept: Vec<Kept>,
    /// The mixer lists the effects of each bus under its strip.
    pub bus_effects: bool,
    pub spectrum: SpectrumChoice,
}

/// Which spectra an equalizer shows behind its curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpectrumChoice {
    /// Of what goes into it.
    pub before: bool,
    /// Of what comes out.
    pub after: bool,
}

impl Default for SpectrumChoice {
    fn default() -> Self {
        Self::BOTH
    }
}

impl SpectrumChoice {
    pub const BOTH: Self = Self { before: true, after: true };

    pub fn any(self) -> bool {
        self.before || self.after
    }

    /// As stored; both where nothing (known) is.
    fn read(data: Option<&Value>) -> Self {
        let on = |side: &str| data.and_then(|data| data.get(side)).and_then(Value::as_bool).unwrap_or(true);
        Self { before: on("before"), after: on("after") }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Edit,
    Show,
}

impl Mode {
    pub fn key(self) -> &'static str {
        match self {
            Mode::Edit => "edit",
            Mode::Show => "show",
        }
    }
}

/// The least opacity of an overlay.
pub const MIN_OPACITY: f64 = 0.05;

/// A side of a panel or of the whole workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    /// The split a panel placed at this edge goes into.
    pub fn direction(self) -> Direction {
        match self {
            Edge::Left | Edge::Right => Direction::Horizontal,
            Edge::Top | Edge::Bottom => Direction::Vertical,
        }
    }

    const ALL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];

    /// The name in stored layouts.
    fn key(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Right => "right",
            Edge::Top => "top",
            Edge::Bottom => "bottom",
        }
    }

    /// Whether a panel placed at this edge goes before the other part.
    fn before(self) -> bool {
        matches!(self, Edge::Left | Edge::Top)
    }
}

/// Where a dragged panel lands on another one: beside it, or in its place (swap).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    Edge(Edge),
    Center,
}

/// Share (percent) a panel docked at an edge of the workspace gets.
pub const DOCK_SIZE: f64 = 30.0;

pub fn panel(id: PanelId) -> Node {
    Node::Panel(id)
}

/// A split from `(node, size)` pairs.
pub fn split(direction: Direction, parts: impl IntoIterator<Item = (Node, f64)>) -> Node {
    let (children, sizes) = parts.into_iter().unzip();
    Node::Split { direction, children, sizes }
}

/// The transport across the top, as high as it needs (0 %); below it the cue list on the left, on the right the inspector
/// while editing, in the show the running cues above the playhead cue. The running cues are hidden while editing;
/// switched on, they come beside the transport.
pub fn default_layout(mode: Mode) -> Layout {
    use Direction::{Horizontal, Vertical};
    let (top, beside, hidden) = match mode {
        Mode::Edit => {
            let top = split(Horizontal, [(panel(PanelId::Transport), 70.0), (panel(PanelId::Active), 30.0)]);
            (top, panel(PanelId::Inspector), PanelId::Playhead)
        }
        Mode::Show => {
            let beside = split(Vertical, [(panel(PanelId::Active), 45.0), (panel(PanelId::Playhead), 55.0)]);
            (panel(PanelId::Transport), beside, PanelId::Inspector)
        }
    };
    let below = split(Horizontal, [(panel(PanelId::Cues), 70.0), (beside, 30.0)]);
    let mut layout = Layout {
        root: split(Vertical, [(top, 0.0), (below, 100.0)]),
        hidden: vec![hidden, PanelId::Stopwatches, PanelId::Soundboard, PanelId::Mixer, PanelId::Commands],
        windows: Vec::new(),
        kept: Vec::new(),
        bus_effects: true,
        spectrum: SpectrumChoice::BOTH,
    };
    if mode == Mode::Edit {
        // Hidden as the operator would, so its place is kept.
        layout.toggle(PanelId::Active);
    }
    layout
}

/// The layout of `mode` from the stored layouts (`LocalSettings.layout`); the default where there is none.
pub fn restore(stored: Option<&Value>, mode: Mode) -> Layout {
    normalized(stored.and_then(|layouts| layouts.get(mode.key())), default_layout(mode))
}

/// Scales sizes to sum to 100; unusable ones become equal shares.
fn scaled(sizes: &[f64]) -> Vec<f64> {
    let total: f64 = sizes.iter().sum();
    if !total.is_finite() || total <= 0.0 || sizes.iter().any(|size| *size < 0.0) {
        return vec![100.0 / sizes.len() as f64; sizes.len()];
    }
    sizes.iter().map(|size| size * 100.0 / total).collect()
}

/// Drops empty splits, replaces one-child splits by their child and merges a split into its parent when both run
/// the same way.
fn tidy(node: Node) -> Option<Node> {
    let Node::Split { direction, children: parts, sizes: shares } = node else { return Some(node) };
    let mut children = Vec::new();
    let mut sizes = Vec::new();
    for (child, size) in parts.into_iter().zip(shares) {
        match tidy(child) {
            None => {}
            Some(Node::Split { direction: inner, children: grandchildren, sizes: inner_sizes })
                if inner == direction =>
            {
                for (grandchild, share) in grandchildren.into_iter().zip(scaled(&inner_sizes)) {
                    children.push(grandchild);
                    sizes.push(size * share / 100.0);
                }
            }
            Some(kept) => {
                children.push(kept);
                sizes.push(size);
            }
        }
    }
    match children.len() {
        0 => None,
        1 => children.pop(),
        _ => Some(Node::Split { direction, sizes: scaled(&sizes), children }),
    }
}

/// Adds a panel at the right edge.
fn added(root: Node, id: PanelId) -> Node {
    match root {
        Node::Split { direction: Direction::Horizontal, mut children, sizes } => {
            let share = 100.0 / (children.len() + 1) as f64;
            let mut sizes: Vec<f64> = sizes.iter().map(|size| size * (100.0 - share) / 100.0).collect();
            children.push(panel(id));
            sizes.push(share);
            Node::Split { direction: Direction::Horizontal, children, sizes }
        }
        root => split(Direction::Horizontal, [(root, 70.0), (panel(id), 30.0)]),
    }
}

/// Where panel `id` is in `root` ([`Kept::beside`]).
fn places_beside(root: &Node, id: PanelId) -> Vec<Beside> {
    let Node::Split { direction, children, sizes } = root else { return Vec::new() };
    let Some(at) = children.iter().position(|child| child.panels().contains(&id)) else { return Vec::new() };
    let mut found = places_beside(&children[at], id);
    let mut siblings: Vec<usize> = (0..children.len()).filter(|&i| i != at).collect();
    siblings.sort_by_key(|&i| i.abs_diff(at));
    found.extend(siblings.into_iter().map(|i| Beside {
        edge: match (direction, at < i) {
            (Direction::Horizontal, true) => Edge::Left,
            (Direction::Horizontal, false) => Edge::Right,
            (Direction::Vertical, true) => Edge::Top,
            (Direction::Vertical, false) => Edge::Bottom,
        },
        panels: children[i].panels(),
        share: sizes[at],
    }));
    found
}

/// Puts panel `id` back beside those of `place` that are in the tree, with its share; the inverse of [`without`] while
/// the rest is as it was. `None` if none of them is there.
fn put_back(root: &Node, id: PanelId, place: &Beside) -> Option<Node> {
    let there = root.panels();
    let beside: Vec<PanelId> = place.panels.iter().copied().filter(|panel| there.contains(panel)).collect();
    if beside.is_empty() { None } else { tidy(put(root, id, &beside, place.edge, place.share)) }
}

/// [`put_back`] in one part of the tree, which has all of `beside`.
fn put(node: &Node, id: PanelId, beside: &[PanelId], edge: Edge, share: f64) -> Node {
    // Beside a whole part of the tree: a split of the two in its place.
    let around = |part: Node| {
        let (new, old) = ((panel(id), share), (part, 100.0 - share));
        split(edge.direction(), if edge.before() { [new, old] } else { [old, new] })
    };
    let Node::Split { direction, children, sizes } = node else { return around(node.clone()) };
    let holds = |child: &Node| child.panels().iter().any(|panel| beside.contains(panel));
    let first = children.iter().position(holds).unwrap_or(0);
    let last = children.iter().rposition(holds).unwrap_or(first);
    let (mut children, mut sizes) = (children.clone(), sizes.clone());
    // A part that has more than those it goes beside: its place is in there.
    if first == last && children[first].panels().len() > beside.len() {
        children[first] = put(&children[first], id, beside, edge, share);
    } else if *direction == edge.direction() {
        // Between the parts of this split, which make room.
        let at = if edge.before() { first } else { last + 1 };
        // All of it went only beside parts as small as they can be; not beside others.
        let all = share >= 100.0 && sizes.iter().any(|size| *size > 0.0);
        let share = if all { 100.0 / (children.len() + 1) as f64 } else { share };
        sizes.iter_mut().for_each(|size| *size *= (100.0 - share) / 100.0);
        children.insert(at, panel(id));
        sizes.insert(at, share);
    } else if first == last {
        children[first] = put(&children[first], id, beside, edge, share);
    } else if last - first + 1 == children.len() {
        return around(node.clone());
    } else {
        // Several in a row: a split that was merged into this one when the panel left.
        let total = sizes[first..=last].iter().sum();
        let shares = scaled(&sizes[first..=last]);
        let run: Vec<Node> = children.drain(first..=last).collect();
        children.insert(first, around(split(*direction, run.into_iter().zip(shares))));
        sizes.splice(first..=last, [total]);
    }
    Node::Split { direction: *direction, children, sizes }
}

/// A panel window as stored (`windows`, [`Kept::window`]); `None` without a known panel.
fn read_window(entry: &Value) -> Option<Detached> {
    let opacity = entry.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    Some(Detached {
        panel: entry.get("panel").and_then(Value::as_str).and_then(PanelId::from_key)?,
        overlay: entry.get("kind").and_then(Value::as_str) == Some("overlay"),
        opacity: if opacity.is_finite() { opacity.clamp(MIN_OPACITY, 1.0) } else { 1.0 },
        rect: RECT.map(|field| entry.get(field).and_then(Value::as_f64).filter(|value| value.is_finite())),
    })
}

fn window_json(window: &Detached) -> Value {
    let mut entry = json!({
        "panel": window.panel.key(),
        "kind": if window.overlay { "overlay" } else { "window" },
        "opacity": window.opacity,
    });
    for (field, value) in RECT.iter().zip(window.rect) {
        entry[*field] = json!(value);
    }
    entry
}

/// Where a panel was, as stored; `None` without a known panel. A place that can't be read is left out.
fn read_kept(entry: &Value) -> Option<Kept> {
    let id = entry.get("panel").and_then(Value::as_str).and_then(PanelId::from_key)?;
    let beside = |place: &Value| {
        let edge = place.get("edge")?.as_str()?;
        let panels = place.get("panels")?.as_array()?;
        Some(Beside {
            edge: Edge::ALL.into_iter().find(|each| each.key() == edge)?,
            panels: panels.iter().filter_map(|panel| PanelId::from_key(panel.as_str()?)).collect(),
            share: place.get("share")?.as_f64().filter(|share| (0.0..=100.0).contains(share))?,
        })
    };
    let places = entry.get("beside").and_then(Value::as_array);
    Some(Kept {
        panel: id,
        beside: places.map(|places| places.iter().filter_map(beside).collect()).unwrap_or_default(),
        window: entry.get("window").and_then(read_window).filter(|window| window.panel == id),
    })
}

fn kept_json(kept: &Kept) -> Value {
    let beside = kept.beside.iter().map(|place| {
        json!({
            "edge": place.edge.key(),
            "panels": place.panels.iter().map(|panel| panel.key()).collect::<Vec<_>>(),
            "share": place.share,
        })
    });
    json!({
        "panel": kept.panel.key(),
        "beside": beside.collect::<Vec<_>>(),
        "window": kept.window.as_ref().map(window_json),
    })
}

/// Checks stored data: drops unknown or repeated panels, repairs sizes and hides panels it does not have (new ones), so
/// the layout keeps its shape.
fn normalized(data: Option<&Value>, fallback: Layout) -> Layout {
    let mut seen = Vec::new();
    let Some(root) = data.and_then(|data| check(data.get("root")?, &mut seen)).and_then(tidy) else {
        return fallback;
    };
    let strings = |field: &str| -> Vec<Value> {
        data.and_then(|data| data.get(field)).and_then(Value::as_array).cloned().unwrap_or_default()
    };
    let mut hidden: Vec<PanelId> = Vec::new();
    for id in strings("hidden").iter().filter_map(|id| PanelId::from_key(id.as_str()?)) {
        if !seen.contains(&id) && !hidden.contains(&id) {
            hidden.push(id);
        }
    }
    let mut windows: Vec<Detached> = Vec::new();
    for window in strings("windows").iter().filter_map(read_window) {
        let id = window.panel;
        if !seen.contains(&id) && !hidden.contains(&id) && !windows.iter().any(|window| window.panel == id) {
            windows.push(window);
        }
    }
    for id in PanelId::ALL {
        if !seen.contains(&id) && !hidden.contains(&id) && !windows.iter().any(|window| window.panel == id) {
            hidden.push(id);
        }
    }
    let there = root.panels();
    let mut kept: Vec<Kept> = Vec::new();
    for entry in strings("kept").iter().filter_map(read_kept) {
        if !there.contains(&entry.panel) && !kept.iter().any(|kept| kept.panel == entry.panel) {
            kept.push(entry);
        }
    }
    let bus_effects = data.and_then(|data| data.get("bus_effects")).and_then(Value::as_bool).unwrap_or(true);
    let spectrum = SpectrumChoice::read(data.and_then(|data| data.get("spectrum")));
    Layout { root, hidden, windows, kept, bus_effects, spectrum }
}

/// The tree without `id`; `None` if nothing is left.
pub fn without(node: &Node, id: PanelId) -> Option<Node> {
    fn drop(node: &Node, id: PanelId) -> Option<Node> {
        match node {
            Node::Panel(panel) => (*panel != id).then(|| node.clone()),
            Node::Split { direction, children, sizes } => {
                let (children, sizes) = children
                    .iter()
                    .zip(sizes)
                    .filter_map(|(child, size)| Some((drop(child, id)?, *size)))
                    .unzip();
                Some(Node::Split { direction: *direction, children, sizes })
            }
        }
    }
    drop(node, id).and_then(tidy)
}

/// Moves panel `id` onto `target`: next to it on the given side, or for [`DropZone::Center`] into its place, swapping
/// the two.
pub fn moved(root: &Node, id: PanelId, target: PanelId, zone: DropZone) -> Node {
    if id == target {
        return root.clone();
    }
    let DropZone::Edge(edge) = zone else {
        fn swap(node: &Node, id: PanelId, target: PanelId) -> Node {
            match node {
                Node::Panel(panel) if *panel == id => Node::Panel(target),
                Node::Panel(panel) if *panel == target => Node::Panel(id),
                Node::Panel(_) => node.clone(),
                Node::Split { direction, children, sizes } => Node::Split {
                    direction: *direction,
                    children: children.iter().map(|child| swap(child, id, target)).collect(),
                    sizes: sizes.clone(),
                },
            }
        }
        return swap(root, id, target);
    };
    let Some(rest) = without(root, id) else {
        return root.clone();
    };
    let direction = edge.direction();
    let before = edge.before();
    fn place(node: Node, id: PanelId, target: PanelId, direction: Direction, before: bool) -> Node {
        match node {
            Node::Panel(panel) if panel == target => {
                let (leaf, node) = ((panel_node(id), 50.0), (node, 50.0));
                split(direction, if before { [leaf, node] } else { [node, leaf] })
            }
            Node::Panel(_) => node,
            Node::Split { direction: own, mut children, mut sizes } => {
                // Beside a panel in a split running the same way: share its space.
                let at = children.iter().position(|child| *child == Node::Panel(target));
                if let Some(at) = at
                    && own == direction
                {
                    let half = sizes[at] / 2.0;
                    sizes[at] = half;
                    let to = if before { at } else { at + 1 };
                    children.insert(to, panel_node(id));
                    sizes.insert(to, half);
                    return Node::Split { direction: own, children, sizes };
                }
                Node::Split {
                    direction: own,
                    children: children
                        .into_iter()
                        .map(|child| place(child, id, target, direction, before))
                        .collect(),
                    sizes,
                }
            }
        }
    }
    tidy(place(rest, id, target, direction, before)).unwrap_or_else(|| root.clone())
}

/// [`panel`] under a name the nested functions of [`moved`] do not shadow.
fn panel_node(id: PanelId) -> Node {
    Node::Panel(id)
}

/// Moves panel `id` to an edge of the workspace, spanning its full width or height.
pub fn docked(root: &Node, id: PanelId, edge: Edge) -> Node {
    let Some(rest) = without(root, id) else {
        return root.clone();
    };
    let leaf = (panel(id), DOCK_SIZE);
    let others = (rest, 100.0 - DOCK_SIZE);
    let parts = if edge.before() { [leaf, others] } else { [others, leaf] };
    tidy(split(edge.direction(), parts)).unwrap_or_else(|| root.clone())
}

impl Node {
    /// The panels in it, in order.
    fn panels(&self) -> Vec<PanelId> {
        match self {
            Node::Panel(id) => vec![*id],
            Node::Split { children, .. } => children.iter().flat_map(Node::panels).collect(),
        }
    }

    /// The split at `path` (child indices from here), if there is one.
    pub fn split_at(&self, path: &[usize]) -> Option<&Node> {
        match (path.split_first(), self) {
            (None, Node::Split { .. }) => Some(self),
            (Some((&first, rest)), Node::Split { children, .. }) => children.get(first)?.split_at(rest),
            _ => None,
        }
    }

    fn split_at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        match path.split_first() {
            None => matches!(self, Node::Split { .. }).then_some(self),
            Some((&first, rest)) => match self {
                Node::Split { children, .. } => children.get_mut(first)?.split_at_mut(rest),
                Node::Panel(_) => None,
            },
        }
    }
}

impl Layout {
    /// New sizes of the split at `path` after dragging a divider; whether anything changed.
    pub fn resize(&mut self, path: &[usize], new: Vec<f64>) -> bool {
        match self.root.split_at_mut(path) {
            Some(Node::Split { children, sizes, .. }) if new.len() == children.len() && *sizes != new => {
                *sizes = new;
                true
            }
            _ => false,
        }
    }

    /// Where the panel is.
    pub fn placement(&self, id: PanelId) -> Placement {
        if self.hidden.contains(&id) {
            return Placement::Hidden;
        }
        match self.windows.iter().find(|window| window.panel == id) {
            Some(window) if window.overlay => Placement::Overlay,
            Some(_) => Placement::Window,
            None => Placement::Main,
        }
    }

    /// Whether the panel can leave the main window: the main window keeps at least one.
    pub fn can_leave(&self, id: PanelId) -> bool {
        self.placement(id) != Placement::Main || without(&self.root, id).is_some()
    }

    /// Switches a panel off, or on where it was last (at the right edge of the main window if it never was anywhere);
    /// whether anything changed.
    pub fn toggle(&mut self, id: PanelId) -> bool {
        let to = match (self.placement(id), self.kept(id).and_then(|kept| kept.window.as_ref())) {
            (Placement::Hidden, Some(window)) if window.overlay => Placement::Overlay,
            (Placement::Hidden, Some(_)) => Placement::Window,
            (Placement::Hidden, None) => Placement::Main,
            _ => Placement::Hidden,
        };
        self.place(id, to)
    }

    fn kept(&self, id: PanelId) -> Option<&Kept> {
        self.kept.iter().find(|kept| kept.panel == id)
    }

    /// Moves a panel to the main window (where it was there, else at the right edge), into a window of its own (the one
    /// it was switched off in, if it was) or switches it off; whether anything changed.
    pub fn place(&mut self, id: PanelId, placement: Placement) -> bool {
        let from = self.placement(id);
        if from == placement || !self.can_leave(id) {
            return false;
        }
        if from.in_window() && placement.in_window() {
            // From one kind of window to the other: the window keeps its place.
            for window in self.windows.iter_mut().filter(|window| window.panel == id) {
                window.overlay = placement == Placement::Overlay;
            }
            return true;
        }
        let mut kept = self.kept(id).cloned().unwrap_or(Kept { panel: id, beside: Vec::new(), window: None });
        if from == Placement::Main
            && let Some(rest) = without(&self.root, id)
        {
            kept.beside = places_beside(&self.root, id);
            self.root = rest;
        }
        let window = self.window(id).cloned().or(kept.window.take());
        self.hidden.retain(|other| *other != id);
        self.windows.retain(|window| window.panel != id);
        self.kept.retain(|kept| kept.panel != id);
        match placement {
            Placement::Main => {
                let back = kept.beside.iter().find_map(|place| put_back(&self.root, id, place));
                self.root = back.unwrap_or_else(|| added(self.root.clone(), id));
                return true;
            }
            Placement::Hidden => {
                self.hidden.push(id);
                kept.window = window;
            }
            Placement::Window | Placement::Overlay => self.windows.push(Detached {
                overlay: placement == Placement::Overlay,
                ..window.unwrap_or(Detached { panel: id, overlay: false, opacity: 1.0, rect: [None; 4] })
            }),
        }
        if !kept.beside.is_empty() || kept.window.is_some() {
            self.kept.push(kept);
        }
        true
    }

    /// The panel's window while it is in one.
    pub fn window(&self, id: PanelId) -> Option<&Detached> {
        self.windows.iter().find(|window| window.panel == id)
    }

    /// The operator moved or resized panel `id`'s window to `rect` (`x`, `y`, `width`, `height`, logical pixels);
    /// whether anything changed.
    pub fn window_moved(&mut self, id: PanelId, rect: [f64; 4]) -> bool {
        let rect = rect.map(Some);
        self.update_window(id, |window| std::mem::replace(&mut window.rect, rect) != rect)
    }

    /// An overlay's opacity, kept between [`MIN_OPACITY`] and 1; whether anything changed.
    pub fn set_opacity(&mut self, id: PanelId, opacity: f64) -> bool {
        let opacity = if opacity.is_finite() { opacity.clamp(MIN_OPACITY, 1.0) } else { 1.0 };
        self.update_window(id, |window| std::mem::replace(&mut window.opacity, opacity) != opacity)
    }

    fn update_window(&mut self, id: PanelId, change: impl FnOnce(&mut Detached) -> bool) -> bool {
        self.windows.iter_mut().find(|window| window.panel == id).is_some_and(change)
    }

    /// As stored.
    pub fn to_json(&self) -> Value {
        fn tree(node: &Node) -> Value {
            match node {
                Node::Panel(id) => json!({ "type": "panel", "panel": id.key() }),
                Node::Split { direction, children, sizes } => json!({
                    "type": "split",
                    "direction": match direction {
                        Direction::Horizontal => "horizontal",
                        Direction::Vertical => "vertical",
                    },
                    "children": children.iter().map(tree).collect::<Vec<_>>(),
                    "sizes": sizes,
                }),
            }
        }
        json!({
            "root": tree(&self.root),
            "hidden": self.hidden.iter().map(|id| id.key()).collect::<Vec<_>>(),
            "windows": self.windows.iter().map(window_json).collect::<Vec<_>>(),
            "kept": self.kept.iter().map(kept_json).collect::<Vec<_>>(),
            "bus_effects": self.bus_effects,
            "spectrum": { "before": self.spectrum.before, "after": self.spectrum.after },
        })
    }
}

/// The stored layouts (`LocalSettings.layout`) with `layout` as the one of `mode`; the other mode's stays as it is.
pub fn stored_with(stored: Option<&Value>, mode: Mode, layout: &Layout) -> Value {
    let mut layouts = stored.filter(|stored| stored.is_object()).cloned().unwrap_or_else(|| json!({}));
    layouts[mode.key()] = layout.to_json();
    layouts
}

fn check(raw: &Value, seen: &mut Vec<PanelId>) -> Option<Node> {
    match raw.get("type")?.as_str()? {
        "panel" => {
            let id = PanelId::from_key(raw.get("panel")?.as_str()?)?;
            if seen.contains(&id) {
                return None;
            }
            seen.push(id);
            Some(panel(id))
        }
        "split" => {
            let direction = match raw.get("direction").and_then(Value::as_str) {
                Some("vertical") => Direction::Vertical,
                _ => Direction::Horizontal,
            };
            let sizes = raw.get("sizes").and_then(Value::as_array);
            let parts = raw.get("children")?.as_array()?.iter().enumerate().filter_map(|(i, child)| {
                let size = sizes.and_then(|sizes| sizes.get(i)).and_then(Value::as_f64).unwrap_or(f64::NAN);
                Some((check(child, seen)?, size))
            });
            Some(split(direction, parts.collect::<Vec<_>>()))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn without_a_stored_layout_the_defaults_apply() {
        assert_eq!(restore(None, Mode::Show), default_layout(Mode::Show));
        assert_eq!(restore(Some(&json!({ "edit": "nonsense" })), Mode::Edit), default_layout(Mode::Edit));
    }

    #[test]
    fn the_show_layout_has_the_playhead_cue_and_the_edit_layout_the_inspector() {
        let show = default_layout(Mode::Show);
        assert!(show.hidden.contains(&PanelId::Inspector) && show.hidden.contains(&PanelId::Stopwatches));
        let edit = default_layout(Mode::Edit);
        assert!(edit.hidden.contains(&PanelId::Playhead));
        // The running cues, hidden while editing, come beside the transport.
        let mut edit = edit;
        assert_eq!(edit.root.panels(), [PanelId::Transport, PanelId::Cues, PanelId::Inspector]);
        assert_eq!(edit.placement(PanelId::Active), Placement::Hidden);
        assert_eq!(stored(&edit), edit);
        assert!(edit.toggle(PanelId::Active));
        let top =
            split(Direction::Horizontal, [(panel(PanelId::Transport), 70.0), (panel(PanelId::Active), 30.0)]);
        assert_eq!(edit.root.split_at(&[0]), Some(&top));
    }

    #[test]
    fn a_stored_layout_is_read_as_the_web_ui_writes_it() {
        let stored = json!({ "show": {
            "root": { "type": "split", "direction": "vertical", "sizes": [0, 100], "children": [
                { "type": "panel", "panel": "transport" },
                { "type": "split", "direction": "horizontal", "sizes": [60, 40], "children": [
                    { "type": "panel", "panel": "cues" }, { "type": "panel", "panel": "active" } ] } ] },
            "hidden": ["inspector", "stopwatches"],
            "windows": [{ "panel": "playhead", "kind": "overlay", "x": 10, "y": null, "opacity": 0.01 }],
        } });
        let layout = restore(Some(&stored), Mode::Show);
        let expected = split(
            Direction::Vertical,
            [
                (panel(PanelId::Transport), 0.0),
                (
                    split(
                        Direction::Horizontal,
                        [(panel(PanelId::Cues), 60.0), (panel(PanelId::Active), 40.0)],
                    ),
                    100.0,
                ),
            ],
        );
        assert_eq!(layout.root, expected);
        assert_eq!(
            layout.hidden,
            [
                PanelId::Inspector,
                PanelId::Stopwatches,
                PanelId::Soundboard,
                PanelId::Mixer,
                PanelId::Commands
            ]
        );
        assert_eq!(
            layout.windows,
            [Detached {
                panel: PanelId::Playhead,
                overlay: true,
                opacity: MIN_OPACITY,
                rect: [Some(10.0), None, None, None]
            }]
        );
    }

    #[test]
    fn unknown_and_repeated_panels_are_dropped_and_missing_ones_hidden() {
        let stored = json!({ "edit": {
            "root": { "type": "split", "direction": "horizontal", "sizes": [1, 1, 2], "children": [
                { "type": "panel", "panel": "cues" }, { "type": "panel", "panel": "gone" },
                { "type": "panel", "panel": "cues" } ] },
            "hidden": ["transport", "transport", "cues", "active", "inspector", "playhead"],
        } });
        let layout = restore(Some(&stored), Mode::Edit);
        assert_eq!(
            layout.hidden,
            [
                PanelId::Transport,
                PanelId::Active,
                PanelId::Inspector,
                PanelId::Playhead,
                // Those the stored layout does not have.
                PanelId::Stopwatches,
                PanelId::Soundboard,
                PanelId::Mixer,
                PanelId::Commands,
            ]
        );
        assert_eq!(layout.root, panel(PanelId::Cues), "the lone cue list");
    }

    /// A layout stored before there was a panel keeps its shape: the panel is hidden, and switched on from the menu.
    #[test]
    fn a_layout_without_a_new_panel_keeps_its_shape() {
        for mode in [Mode::Edit, Mode::Show] {
            let mut before = default_layout(mode);
            before.hidden.retain(|id| *id != PanelId::Mixer);
            let stored = json!({ mode.key(): before.to_json() });
            let mut layout = restore(Some(&stored), mode);
            assert_eq!(layout.root, before.root);
            assert_eq!(layout.placement(PanelId::Mixer), Placement::Hidden);
            assert!(layout.toggle(PanelId::Mixer));
            assert_eq!(layout.placement(PanelId::Mixer), Placement::Main);
        }
    }

    #[test]
    fn splits_running_the_same_way_merge_and_bad_sizes_become_equal() {
        let nested = split(
            Direction::Horizontal,
            [
                (panel(PanelId::Cues), 50.0),
                (
                    split(
                        Direction::Horizontal,
                        [(panel(PanelId::Active), 1.0), (panel(PanelId::Playhead), 3.0)],
                    ),
                    50.0,
                ),
            ],
        );
        let Some(Node::Split { children, sizes, .. }) = tidy(nested) else { panic!("a split") };
        assert_eq!(children.len(), 3);
        assert_eq!(sizes, [50.0, 12.5, 37.5]);
        assert_eq!(scaled(&[f64::NAN, 1.0]), [50.0, 50.0]);
        assert_eq!(scaled(&[f64::MAX, f64::MAX]), [50.0, 50.0], "a sum beyond all numbers");
    }

    #[test]
    fn panels_are_switched_off_and_on_and_the_last_one_stays() {
        let mut layout = default_layout(Mode::Show);
        assert_eq!(layout.placement(PanelId::Inspector), Placement::Hidden);
        assert!(layout.place(PanelId::Active, Placement::Hidden));
        assert_eq!(layout.placement(PanelId::Active), Placement::Hidden);
        assert!(!format!("{:?}", layout.root).contains("Active"));
        assert!(layout.place(PanelId::Active, Placement::Main));
        assert_eq!(layout, default_layout(Mode::Show), "where it was");
        // One that never was anywhere: at the right edge of the top split.
        assert!(layout.place(PanelId::Inspector, Placement::Main));
        let Node::Split { direction: Direction::Horizontal, children, .. } = &layout.root else {
            panic!("a horizontal split at the top: {:?}", layout.root)
        };
        assert_eq!(children.last(), Some(&panel(PanelId::Inspector)));
        assert!(!layout.place(PanelId::Active, Placement::Main), "already there");

        let mut lone = Layout { root: panel(PanelId::Cues), ..default_layout(Mode::Show) };
        assert!(!lone.can_leave(PanelId::Cues));
        assert!(!lone.place(PanelId::Cues, Placement::Hidden));
        assert!(!lone.toggle(PanelId::Cues));
    }

    /// The layout as it is read after it was stored.
    fn stored(layout: &Layout) -> Layout {
        restore(Some(&stored_with(None, Mode::Edit, layout)), Mode::Edit)
    }

    /// Folding the mixer's lists of effects is kept per mode; a layout stored before there were any shows them.
    #[test]
    fn folded_lists_of_effects_stay_folded() {
        let mut layout = default_layout(Mode::Edit);
        layout.bus_effects = false;
        let mut both = stored_with(None, Mode::Edit, &layout);
        assert_eq!(stored(&layout), layout);
        assert!(restore(Some(&both), Mode::Show).bus_effects);
        both["edit"].as_object_mut().unwrap().remove("bus_effects");
        assert!(restore(Some(&both), Mode::Edit).bus_effects);
    }

    /// The spectra an equalizer shows are kept; a layout stored before there were any shows both.
    #[test]
    fn the_spectra_chosen_stay_chosen() {
        let mut layout = default_layout(Mode::Edit);
        layout.spectrum = SpectrumChoice { before: false, after: true };
        let mut both = stored_with(None, Mode::Edit, &layout);
        assert_eq!(stored(&layout), layout);
        both["edit"].as_object_mut().unwrap().remove("spectrum");
        assert_eq!(restore(Some(&both), Mode::Edit).spectrum, SpectrumChoice::BOTH);
    }

    /// The same tree, but for rounding in the sizes.
    fn assert_same(node: &Node, expected: &Node) {
        match (node, expected) {
            (
                Node::Split { direction, children, sizes },
                Node::Split { direction: wanted, children: others, sizes: shares },
            ) if direction == wanted && children.len() == others.len() => {
                let close = sizes.iter().zip(shares).all(|(size, share)| (size - share).abs() < 1e-6);
                assert!(close, "{node:?}\n{expected:?}");
                children.iter().zip(others).for_each(|(child, other)| assert_same(child, other));
            }
            _ => assert_eq!(node, expected),
        }
    }

    /// Each panel of a nested layout comes back exactly where it was, also from the stored layout.
    #[test]
    fn a_panel_comes_back_where_it_was() {
        use Direction::{Horizontal, Vertical};
        let right = split(Vertical, [(panel(PanelId::Active), 40.0), (panel(PanelId::Inspector), 60.0)]);
        let middle = split(
            Horizontal,
            [(panel(PanelId::Cues), 50.0), (right, 30.0), (panel(PanelId::Playhead), 20.0)],
        );
        let bottom = split(
            Horizontal,
            [
                (panel(PanelId::Stopwatches), 25.0),
                (panel(PanelId::Soundboard), 45.0),
                (panel(PanelId::Mixer), 30.0),
            ],
        );
        let root = split(
            Vertical,
            [
                (panel(PanelId::Transport), 0.0),
                (middle, 70.0),
                (bottom, 20.0),
                (panel(PanelId::Commands), 10.0),
            ],
        );
        let before = Layout {
            root,
            hidden: Vec::new(),
            windows: Vec::new(),
            kept: Vec::new(),
            ..default_layout(Mode::Edit)
        };
        for id in PanelId::ALL {
            let mut layout = before.clone();
            assert!(layout.toggle(id));
            layout = stored(&layout);
            assert_eq!(layout.placement(id), Placement::Hidden);
            assert!(layout.toggle(id));
            assert_same(&layout.root, &before.root);
            assert!(layout.kept.is_empty() && layout.hidden.is_empty());
        }
        // Two beside each other, back in the opposite order.
        let mut layout = before.clone();
        for id in [PanelId::Active, PanelId::Inspector, PanelId::Inspector, PanelId::Active] {
            assert!(layout.toggle(id));
        }
        assert_same(&layout.root, &before.root);
        // The panel it was beside has gone elsewhere meanwhile: still shown once.
        let mut layout = before.clone();
        assert!(layout.toggle(PanelId::Active));
        layout.root = docked(&layout.root, PanelId::Inspector, Edge::Left);
        assert!(layout.toggle(PanelId::Active));
        assert_eq!(layout.root.panels().len(), PanelId::ALL.len());
        assert_eq!(layout.placement(PanelId::Active), Placement::Main);
    }

    /// Where hiding a panel merged what it was stacked on into the row around, showing it takes them apart again.
    #[test]
    fn a_merged_split_comes_apart_again() {
        use Direction::{Horizontal, Vertical};
        let row = split(Horizontal, [(panel(PanelId::Cues), 60.0), (panel(PanelId::Active), 40.0)]);
        let column = split(Vertical, [(panel(PanelId::Transport), 10.0), (row, 90.0)]);
        let before = split(Horizontal, [(column, 70.0), (panel(PanelId::Inspector), 30.0)]);
        let mut layout = Layout { root: before.clone(), ..default_layout(Mode::Edit) };
        assert!(layout.toggle(PanelId::Transport));
        assert!(matches!(&layout.root, Node::Split { children, .. } if children.len() == 3), "merged");
        assert!(layout.toggle(PanelId::Transport));
        assert_same(&layout.root, &before);
    }

    #[test]
    fn a_panel_switched_off_in_a_window_comes_back_in_it() {
        let mut layout = default_layout(Mode::Show);
        assert!(layout.place(PanelId::Active, Placement::Overlay));
        assert!(layout.window_moved(PanelId::Active, [10.0, 20.0, 300.0, 200.0]));
        assert!(layout.set_opacity(PanelId::Active, 0.5));
        let window = layout.window(PanelId::Active).cloned();
        assert!(layout.toggle(PanelId::Active));
        assert_eq!(layout.placement(PanelId::Active), Placement::Hidden);
        layout = stored(&layout);
        assert!(layout.toggle(PanelId::Active));
        assert_eq!(layout.window(PanelId::Active).cloned(), window);
        // From the window to its place in the main window.
        assert!(layout.place(PanelId::Active, Placement::Main));
        assert_same(&layout.root, &default_layout(Mode::Show).root);
    }

    /// The transport over the cue list, beside which the running cues are above the inspector.
    fn edit_root() -> Node {
        use Direction::{Horizontal, Vertical};
        let beside = split(Vertical, [(panel(PanelId::Active), 45.0), (panel(PanelId::Inspector), 55.0)]);
        let below = split(Horizontal, [(panel(PanelId::Cues), 70.0), (beside, 30.0)]);
        split(Vertical, [(panel(PanelId::Transport), 0.0), (below, 100.0)])
    }

    #[test]
    fn a_panel_dropped_beside_another_shares_its_space() {
        // The inspector below the transport's split sibling: onto the cue list's right.
        let root = moved(&edit_root(), PanelId::Inspector, PanelId::Cues, DropZone::Edge(Edge::Right));
        let expected = split(
            Direction::Vertical,
            [
                (panel(PanelId::Transport), 0.0),
                (
                    split(
                        Direction::Horizontal,
                        [
                            (panel(PanelId::Cues), 35.0),
                            (panel(PanelId::Inspector), 35.0),
                            (panel(PanelId::Active), 30.0),
                        ],
                    ),
                    100.0,
                ),
            ],
        );
        assert_eq!(root, expected);
        // Below the cue list: a new split in its place.
        let root = moved(&edit_root(), PanelId::Active, PanelId::Cues, DropZone::Edge(Edge::Bottom));
        let Some(Node::Split { children, .. }) = root.split_at(&[1]) else { panic!("{root:?}") };
        assert_eq!(
            children[0],
            split(Direction::Vertical, [(panel(PanelId::Cues), 50.0), (panel(PanelId::Active), 50.0)])
        );
        assert_eq!(children[1], panel(PanelId::Inspector));
    }

    #[test]
    fn a_panel_dropped_in_the_middle_swaps_places() {
        let root = moved(&edit_root(), PanelId::Transport, PanelId::Inspector, DropZone::Center);
        let text = format!("{root:?}");
        assert!(text.find("Inspector") < text.find("Cues"), "{text}");
        assert_eq!(moved(&root, PanelId::Transport, PanelId::Inspector, DropZone::Center), edit_root());
        assert_eq!(moved(&edit_root(), PanelId::Cues, PanelId::Cues, DropZone::Center), edit_root());
    }

    #[test]
    fn a_docked_panel_spans_the_whole_edge() {
        let root = docked(&edit_root(), PanelId::Inspector, Edge::Left);
        let Node::Split { direction: Direction::Horizontal, children, sizes } = &root else {
            panic!("{root:?}")
        };
        assert_eq!(children[0], panel(PanelId::Inspector));
        assert_eq!(*sizes, [DOCK_SIZE, 100.0 - DOCK_SIZE]);
        // At the bottom of a vertical root: merged into it (the panels left beside the cue list too).
        let root = docked(&edit_root(), PanelId::Cues, Edge::Bottom);
        let Node::Split { direction: Direction::Vertical, children, sizes } = &root else {
            panic!("{root:?}")
        };
        assert_eq!(children.len(), 4);
        assert_eq!(children[3], panel(PanelId::Cues));
        assert_eq!(sizes[3], DOCK_SIZE);
        // The last panel stays where it is.
        assert_eq!(docked(&panel(PanelId::Cues), PanelId::Cues, Edge::Top), panel(PanelId::Cues));
    }

    #[test]
    fn a_split_is_resized_by_its_path() {
        let mut layout = default_layout(Mode::Show);
        assert!(layout.resize(&[1, 1], vec![30.0, 70.0]));
        let Some(Node::Split { sizes, .. }) = layout.root.split_at(&[1, 1]) else { panic!() };
        assert_eq!(*sizes, [30.0, 70.0]);
        assert!(!layout.resize(&[1, 1], vec![30.0, 70.0]), "unchanged");
        assert!(!layout.resize(&[1, 1], vec![100.0]), "one size per pane");
        assert!(!layout.resize(&[0], vec![50.0, 50.0]), "a panel, not a split");
    }

    #[test]
    fn a_window_keeps_its_place_and_the_other_mode_is_left_alone() {
        let stored = json!({
            "edit": "kept as it is",
            "show": { "root": { "type": "panel", "panel": "cues" },
                "windows": [{ "panel": "playhead", "kind": "window", "x": 10, "y": 20, "width": 300, "height": 200 }] },
        });
        let mut layout = restore(Some(&stored), Mode::Show);
        assert_eq!(layout.placement(PanelId::Playhead), Placement::Window);
        assert!(layout.place(PanelId::Playhead, Placement::Overlay));
        let saved = stored_with(Some(&stored), Mode::Show, &layout);
        assert_eq!(saved["edit"], "kept as it is");
        assert_eq!(saved["show"]["windows"][0]["kind"], "overlay");
        assert_eq!(saved["show"]["windows"][0]["x"], 10.0);
        // Read back, the same layout.
        assert_eq!(restore(Some(&saved), Mode::Show), layout);
    }

    #[test]
    fn a_window_takes_its_new_place_and_opacity() {
        let mut layout = default_layout(Mode::Show);
        assert!(!layout.window_moved(PanelId::Active, [1.0, 2.0, 3.0, 4.0]), "not in a window");
        assert!(layout.place(PanelId::Active, Placement::Overlay));
        assert!(layout.window_moved(PanelId::Active, [10.0, 20.0, 300.0, 200.0]));
        assert!(!layout.window_moved(PanelId::Active, [10.0, 20.0, 300.0, 200.0]), "unchanged");
        assert!(layout.set_opacity(PanelId::Active, 0.0));
        let window = layout.window(PanelId::Active).unwrap();
        assert_eq!(window.rect, [Some(10.0), Some(20.0), Some(300.0), Some(200.0)]);
        assert_eq!(window.opacity, MIN_OPACITY);
        // Back to the main window and out again: a new window, where the system puts it.
        assert!(layout.place(PanelId::Active, Placement::Main));
        assert!(layout.place(PanelId::Active, Placement::Window));
        assert_eq!(layout.window(PanelId::Active).unwrap().rect, [None; 4]);
    }
}
