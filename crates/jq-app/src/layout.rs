//! Layout of the main view, as the web UI keeps it (`app/src/lib/layout.svelte.ts`): panels in nested splits, one
//! layout for edit and one for show mode, stored with the machine settings (`LocalSettings.layout`, `{ edit, show
//! }`) in the same form, so both frontends read each other's. Each panel is in exactly one place: the tree,
//! `hidden` or `windows`. Which panels exist is [`PanelId`].
//!
//! Panels can be switched off and on again ([`Layout::place`], the layout menu) and the layout reset; the result is
//! stored with [`stored_with`]. Moving, resizing and panel windows come later.

use serde_json::{Value, json};

use crate::panels::PanelId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// Where a panel is (`Placement`): in the main window, in a window of its own (of a kind), or switched off.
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

const MIN_OPACITY: f64 = 0.05;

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
        hidden: vec![hidden, PanelId::Stopwatches],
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
    if total.is_nan() || total <= 0.0 || sizes.iter().any(|size| size.is_nan() || *size < 0.0) {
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
            root = added(root, id);
        }
    }
    Layout { root, hidden, windows }
}

/// The tree without `id`; `None` if nothing is left (`without`).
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

impl Layout {
    /// Where the panel is (`placement`).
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

    /// Whether the panel can leave the main window: the main window keeps at least one (`canLeave`).
    pub fn can_leave(&self, id: PanelId) -> bool {
        self.placement(id) != Placement::Main || without(&self.root, id).is_some()
    }

    /// Moves a panel to the main window (at the right edge), into a window of its own or switches it off
    /// (`place`); whether anything changed.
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

    /// As stored (`Layout` of `lib/layout.svelte.ts`).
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
        assert_eq!(layout.hidden, [PanelId::Inspector, PanelId::Stopwatches]);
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
            [PanelId::Transport, PanelId::Active, PanelId::Inspector, PanelId::Playhead]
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
}
