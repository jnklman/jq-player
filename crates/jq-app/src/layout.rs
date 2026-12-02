//! Layout of the main view, as the web UI keeps it (`app/src/lib/layout.svelte.ts`): panels in nested splits, one
//! layout for edit and one for show mode, stored with the machine settings (`LocalSettings.layout`, `{ edit, show
//! }`) in the same form, so both frontends read each other's. Each panel is in exactly one place: the tree,
//! `hidden` or `windows`. Which panels exist is [`PanelId`].
//!
//! For now the layout is only read; moving, resizing and panel windows come later.

use serde_json::Value;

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
}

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
    fn key(self) -> &'static str {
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
            [Detached { panel: PanelId::Playhead, overlay: true, opacity: MIN_OPACITY }]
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
}
