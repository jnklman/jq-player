//! Layout of the main view: panels in nested splits, one layout for edit and one for show mode, stored with the machine
//! settings (`LocalSettings.layout`, `{ edit, show }`). Each panel is in exactly one place: the tree, `hidden` or
//! `windows`. Which panels exist is [`PanelId`].
//!
//! Panels can be switched off and on again ([`Layout::place`], the layout menu), moved onto another panel
//! ([`moved`]) or to an edge of the workspace ([`docked`]), the panes of a split resized ([`Layout::resize`]) and the
//! layout reset; the result is stored with [`stored_with`]. A panel in a window of its own ([`Detached`]) keeps where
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

/// The transport across the top, as high as it needs (0 %); below it the cue list on the left, on the right the
/// running cues above the inspector while editing, above the playhead cue in the show.
pub fn default_layout(mode: Mode) -> Layout {
    let (beside, hidden) = match mode {
        Mode::Edit => (PanelId::Inspector, PanelId::Playhead),
        Mode::Show => (PanelId::Playhead, PanelId::Inspector),
    };
    Layout {
        root: split(
            Direction::Vertical,
            [
                (panel(PanelId::Transport), 0.0),
                (
                    split(
                        Direction::Horizontal,
                        [
                            (panel(PanelId::Cues), 70.0),
                            (
                                split(
                                    Direction::Vertical,
                                    [(panel(PanelId::Active), 45.0), (panel(beside), 55.0)],
                                ),
                                30.0,
                            ),
                        ],
                    ),
                    100.0,
                ),
            ],
        ),
        hidden: vec![hidden, PanelId::Stopwatches, PanelId::Soundboard],
        windows: Vec::new(),
    }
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

/// Checks stored data: drops unknown or repeated panels, repairs sizes and adds known panels that are neither
/// placed nor hidden (e.g. new ones).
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
    for entry in strings("windows") {
        let Some(id) = entry.get("panel").and_then(Value::as_str).and_then(PanelId::from_key) else {
            continue;
        };
        if seen.contains(&id) || hidden.contains(&id) || windows.iter().any(|window| window.panel == id) {
            continue;
        }
        let opacity = entry.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
        windows.push(Detached {
            panel: id,
            overlay: entry.get("kind").and_then(Value::as_str) == Some("overlay"),
            opacity: if opacity.is_finite() { opacity.clamp(MIN_OPACITY, 1.0) } else { 1.0 },
            rect: RECT
                .map(|field| entry.get(field).and_then(Value::as_f64).filter(|value| value.is_finite())),
        });
    }
    let mut root = root;
    for id in PanelId::ALL {
        if !seen.contains(&id) && !hidden.contains(&id) && !windows.iter().any(|window| window.panel == id) {
            // A layout stored before there was a soundboard keeps its shape.
            if id == PanelId::Soundboard { hidden.push(id) } else { root = added(root, id) }
        }
    }
    Layout { root, hidden, windows }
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

    /// Moves a panel to the main window (at the right edge), into a window of its own or switches it off;
    /// whether anything changed.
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
        let window = self.windows.iter().find(|window| window.panel == id).cloned();
        if from == Placement::Main
            && let Some(rest) = without(&self.root, id)
        {
            self.root = rest;
        }
        self.hidden.retain(|other| *other != id);
        self.windows.retain(|window| window.panel != id);
        match placement {
            Placement::Main => self.root = added(self.root.clone(), id),
            Placement::Hidden => self.hidden.push(id),
            Placement::Window | Placement::Overlay => self.windows.push(Detached {
                overlay: placement == Placement::Overlay,
                ..window.unwrap_or(Detached { panel: id, overlay: false, opacity: 1.0, rect: [None; 4] })
            }),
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
        let windows: Vec<Value> = self
            .windows
            .iter()
            .map(|window| {
                let mut entry = json!({
                    "panel": window.panel.key(),
                    "kind": if window.overlay { "overlay" } else { "window" },
                    "opacity": window.opacity,
                });
                for (field, value) in RECT.iter().zip(window.rect) {
                    entry[*field] = json!(value);
                }
                entry
            })
            .collect();
        json!({
            "root": tree(&self.root),
            "hidden": self.hidden.iter().map(|id| id.key()).collect::<Vec<_>>(),
            "windows": windows,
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
        assert_eq!(layout.hidden, [PanelId::Inspector, PanelId::Stopwatches, PanelId::Soundboard]);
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
    fn unknown_and_repeated_panels_are_dropped_and_missing_ones_added() {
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
                // Hidden where the stored layout does not know it yet.
                PanelId::Soundboard,
            ]
        );
        // The lone cue list plus the stopwatches, added at the right.
        assert_eq!(
            layout.root,
            split(Direction::Horizontal, [(panel(PanelId::Cues), 70.0), (panel(PanelId::Stopwatches), 30.0)])
        );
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
        // Back at the right edge of the top split.
        let Node::Split { direction: Direction::Horizontal, children, .. } = &layout.root else {
            panic!("a horizontal split at the top: {:?}", layout.root)
        };
        assert_eq!(children.last(), Some(&panel(PanelId::Active)));
        assert!(!layout.place(PanelId::Active, Placement::Main), "already there");

        let mut lone = Layout { root: panel(PanelId::Cues), hidden: Vec::new(), windows: Vec::new() };
        assert!(!lone.can_leave(PanelId::Cues));
        assert!(!lone.place(PanelId::Cues, Placement::Hidden));
    }

    fn edit_root() -> Node {
        default_layout(Mode::Edit).root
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
        let mut layout = default_layout(Mode::Edit);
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
