//! The sizes of a split's panes: a stored share per pane (percent of the split), each held at its least share
//! ([`min_shares`]: enough for the panels' least sizes, [`PanelId::min_size`]), the result shown ([`validated`]) and
//! moved by a divider ([`adjusted`]). Where the split is too small for all of that, the panels that keep their content's
//! height (the transport) still get it, and the others share the rest.

use std::collections::HashMap;

use crate::layout::{Direction, Mode, Node};
use crate::panels::PanelId;

/// Thickness (px) of a divider between panes.
pub const HANDLE: f32 = 16.0;

/// Smallest pane that needs nothing (or nothing known yet), in percent of its split.
pub const MIN_SHARE: f64 = 8.0;

/// What a divider moves by per arrow key in percent.
pub const KEY_STEP: f64 = 10.0;

/// Shares closer than this count as equal.
const EPSILON: f64 = 1e-9;

/// The least height (px) of the panels that keep their content's height, as last measured.
pub type FitHeights = HashMap<PanelId, f32>;

/// What the panels' least sizes depend on.
#[derive(Clone, Debug)]
pub struct Needs {
    pub fit: FitHeights,
    pub mode: Mode,
}

/// What a part of the layout needs along a direction, px.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Need {
    /// What it always gets: the heights of the panels that keep their content's.
    pub must: f32,
    /// What its panels are of use at, `must` included.
    pub least: f32,
}

/// What a part of the layout needs along `direction` (vertical: height, horizontal: width): parts stacked in that
/// direction add up, side by side the largest counts.
pub fn need(node: &Node, direction: Direction, needs: &Needs) -> Need {
    match node {
        Node::Panel(id) => {
            let (width, height) = id.min_size(needs.mode);
            match direction {
                Direction::Vertical => {
                    let must = needs.fit.get(id).copied().unwrap_or(0.0);
                    Need { must, least: must.max(height) }
                }
                Direction::Horizontal => Need { must: 0.0, least: width },
            }
        }
        Node::Split { direction: own, children, .. } => {
            let parts = children.iter().map(|child| need(child, direction, needs));
            if *own == direction {
                let handles = HANDLE * (children.len() - 1) as f32;
                let sum = parts
                    .fold(Need::default(), |a, b| Need { must: a.must + b.must, least: a.least + b.least });
                Need { must: sum.must + handles, least: sum.least + handles }
            } else {
                parts.fold(Need::default(), |a, b| Need {
                    must: a.must.max(b.must),
                    least: a.least.max(b.least),
                })
            }
        }
    }
}

/// The room (px) the panes of a split `size` px long share, without its dividers.
pub fn room(size: f32, panes: usize) -> f32 {
    size - HANDLE * panes.saturating_sub(1) as f32
}

/// How much of the room that is too small for all least sizes is held for them, in proportion; the rest goes by the stored
/// shares, so the dividers still move.
const TIGHT: f32 = 0.7;

/// Least share (percent) of each pane of a split `size` px long in its direction: enough for what its panels need where
/// the split has room for it ([`MIN_SHARE`] for panes that need nothing). With too little room all get what they must
/// have and hold a part of the rest; without room for that either, it is shared out in proportion and the panels
/// scroll. Never more than all of it together.
pub fn min_shares(children: &[Node], direction: Direction, size: f32, needs: &Needs) -> Vec<f64> {
    let room = room(size, children.len());
    if room <= 0.0 {
        return vec![MIN_SHARE; children.len()];
    }
    let needs: Vec<Need> = children.iter().map(|child| need(child, direction, needs)).collect();
    let must: f32 = needs.iter().map(|need| need.must).sum();
    let least: f32 = needs.iter().map(|need| need.least).sum();
    let share = |px: f32| if px > 0.0 { f64::from(px) * 100.0 / f64::from(room) } else { MIN_SHARE };
    let shares: Vec<f64> = if least <= room {
        needs.iter().map(|need| share(need.least)).collect()
    } else if must < room {
        let part = (room - must) / (least - must) * TIGHT;
        needs.iter().map(|need| share(need.must + (need.least - need.must) * part)).collect()
    } else {
        needs.iter().map(|need| share(need.must)).collect()
    };
    let total: f64 = shares.iter().sum();
    if total > 100.0 { shares.iter().map(|share| share * 100.0 / total).collect() } else { shares }
}

/// A pane's share held between its least share and all of it.
fn held(size: f64, min: f64) -> f64 {
    if size < min - EPSILON { min } else { size.min(100.0) }
}

fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() < EPSILON
}

/// The shares shown for the stored ones: scaled to 100 and each pane held at its least share, what one gains taken from
/// the first that can give it. A pane stored at 0 % (the transport) is thus as large as it needs.
pub fn validated(sizes: &[f64], mins: &[f64]) -> Vec<f64> {
    let total: f64 = sizes.iter().sum();
    let mut next: Vec<f64> = if equal(total, 100.0) || total <= 0.0 {
        sizes.to_vec()
    } else {
        sizes.iter().map(|size| size * 100.0 / total).collect()
    };
    let min = |i: usize| mins.get(i).copied().unwrap_or(MIN_SHARE);
    let mut remaining = 0.0;
    for (i, size) in next.iter_mut().enumerate() {
        let safe = held(*size, min(i));
        if *size != safe {
            remaining += *size - safe;
            *size = safe;
        }
    }
    if !equal(remaining, 0.0) {
        for (i, size) in next.iter_mut().enumerate() {
            let safe = held(*size + remaining, min(i));
            if *size != safe {
                remaining -= safe - *size;
                *size = safe;
                if equal(remaining, 0.0) {
                    break;
                }
            }
        }
    }
    next
}

/// The shares after moving the divider after pane `handle` by `delta` percent: the panes on one side give what they can
/// down to their least shares, the nearest first, and the pane on the other side next to the divider takes it. `layout`
/// is what the drag started from, so the panes follow the pointer back as well.
pub fn adjusted(layout: &[f64], mins: &[f64], handle: usize, delta: f64) -> Vec<f64> {
    let count = layout.len();
    if equal(delta, 0.0) || handle + 1 >= count {
        return layout.to_vec();
    }
    let min = |i: usize| mins.get(i).copied().unwrap_or(MIN_SHARE);
    let (before, after) = (handle, handle + 1);
    // How much the growing side can take at most.
    let growing: Vec<usize> =
        if delta < 0.0 { (after..count).collect() } else { (0..=before).rev().collect() };
    let available: f64 = growing.iter().map(|&i| held(100.0, min(i)) - layout[i]).sum();
    let delta = delta.signum() * delta.abs().min(available.abs());
    // The shrinking side gives it, from the divider outwards.
    let shrinking: Vec<usize> =
        if delta < 0.0 { (0..=before).rev().collect() } else { (after..count).collect() };
    let mut next = layout.to_vec();
    let mut applied = 0.0;
    for i in shrinking {
        let remaining = delta.abs() - applied;
        let safe = held(layout[i] - remaining, min(i));
        if !equal(layout[i], safe) {
            applied += layout[i] - safe;
            next[i] = safe;
            if applied >= delta.abs() - EPSILON {
                break;
            }
        }
    }
    if equal(applied, 0.0) {
        return layout.to_vec();
    }
    let pivot = if delta < 0.0 { after } else { before };
    let unsafe_size = layout[pivot] + applied;
    let safe = held(unsafe_size, min(pivot));
    next[pivot] = safe;
    // The pivot could not take all of it: the panes beyond it take the rest.
    if !equal(safe, unsafe_size) {
        let mut remaining = unsafe_size - safe;
        let beyond: Vec<usize> =
            if delta < 0.0 { (after..count).collect() } else { (0..=before).rev().collect() };
        for i in beyond {
            let safe = held(next[i] + remaining, min(i));
            if !equal(next[i], safe) {
                remaining -= safe - next[i];
                next[i] = safe;
            }
            if equal(remaining, 0.0) {
                break;
            }
        }
    }
    if equal(next.iter().sum(), 100.0) { next } else { layout.to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Mode, default_layout, panel};

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    fn needs(transport: f32) -> Needs {
        Needs { fit: FitHeights::from([(PanelId::Transport, transport)]), mode: Mode::Show }
    }

    fn least(id: PanelId) -> (f32, f32) {
        id.min_size(Mode::Show)
    }

    #[test]
    fn every_pane_gets_what_its_panels_need() {
        let root = default_layout(Mode::Show).root;
        let Node::Split { children, direction, .. } = &root else { panic!() };
        let needs = needs(116.0);
        let beside = least(PanelId::Active).1 + least(PanelId::Playhead).1 + HANDLE;
        // Of 1000 px the transport takes 116, however little it is stored with.
        let mins = min_shares(children, *direction, 1000.0 + HANDLE, &needs);
        assert!(close(&mins, &[11.6, f64::from(beside) / 10.0]), "{mins:?}");
        assert!(close(&validated(&[0.0, 100.0], &mins), &[11.6, 88.4]));
        let width = least(PanelId::Cues).0 + HANDLE + least(PanelId::Active).0;
        assert_eq!(need(&root, Direction::Horizontal, &needs), Need { must: HANDLE, least: width });
        let height = 116.0 + HANDLE + beside;
        assert_eq!(
            need(&root, Direction::Vertical, &needs),
            Need { must: 116.0 + 2.0 * HANDLE, least: height }
        );
    }

    /// The cue list does not change its width with the mode, however wide the window.
    #[test]
    fn the_cue_list_is_as_wide_in_both_default_layouts() {
        let shares = |mode, width| {
            let root = default_layout(mode).root;
            let Some(Node::Split { children, direction, sizes }) = root.split_at(&[1]) else { panic!() };
            let mins = min_shares(children, *direction, width, &Needs { mode, ..needs(190.0) });
            validated(sizes, &mins)
        };
        for width in [700.0, 1130.0, 1250.0, 1400.0, 1900.0, 2500.0] {
            let (edit, show) = (shares(Mode::Edit, width), shares(Mode::Show, width));
            assert!(close(&edit, &show), "{width}: {edit:?} {show:?}");
        }
    }

    /// Too small for everything: the transport is as high as ever, the others can still be moved by the dividers.
    #[test]
    fn without_room_for_all_the_transport_comes_first() {
        let children = [panel(PanelId::Transport), panel(PanelId::Cues), panel(PanelId::Playhead)];
        let mins = min_shares(&children, Direction::Vertical, 300.0 + 2.0 * HANDLE, &needs(120.0));
        assert!(close(&mins[..1], &[40.0]), "{mins:?}");
        let rest: f64 = mins[1..].iter().sum();
        assert!(close(&[rest], &[60.0 * f64::from(TIGHT)]) && mins[1] > mins[2], "{mins:?}");
        // Without room for the transports either they share it.
        let children = [panel(PanelId::Transport), panel(PanelId::Transport)];
        let mins = min_shares(&children, Direction::Vertical, 100.0 + HANDLE, &needs(120.0));
        assert!(close(&mins, &[50.0, 50.0]), "{mins:?}");
        assert_eq!(min_shares(&children, Direction::Vertical, 0.0, &needs(120.0)), [MIN_SHARE, MIN_SHARE]);
    }

    #[test]
    fn shares_not_adding_up_are_scaled() {
        assert!(close(&validated(&[1.0, 3.0], &[0.0, 0.0]), &[25.0, 75.0]));
    }

    #[test]
    fn a_divider_moves_the_panes_beside_it_within_their_least_shares() {
        let mins = [10.0, 10.0, 10.0];
        let start = [30.0, 40.0, 30.0];
        assert!(close(&adjusted(&start, &mins, 0, 10.0), &[40.0, 30.0, 30.0]));
        assert!(close(&adjusted(&start, &mins, 0, -10.0), &[20.0, 50.0, 30.0]));
        // Past the next pane's least share the one after it gives as well.
        assert!(close(&adjusted(&start, &mins, 0, 50.0), &[80.0, 10.0, 10.0]));
        // No further than every pane on that side allows.
        assert!(close(&adjusted(&start, &mins, 0, 90.0), &[80.0, 10.0, 10.0]));
        assert!(close(&adjusted(&start, &mins, 1, -100.0), &[10.0, 10.0, 80.0]));
        // Nothing to give: as it was.
        assert_eq!(adjusted(&[10.0, 90.0], &[10.0, 10.0], 0, -5.0), [10.0, 90.0]);
        assert_eq!(adjusted(&start, &mins, 0, 0.0), start);
    }

    #[test]
    fn the_room_of_a_split_is_without_its_dividers() {
        assert_eq!(room(116.0, 2), 100.0);
    }
}
