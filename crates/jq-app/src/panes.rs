//! The sizes of a split's panes, as the web UI's resizable panes (paneforge, under `LayoutTree.svelte`) work them out:
//! a stored share per pane (percent of the split), each held at its least share ([`min_shares`], from
//! `components/layout/fit.svelte.ts`: high enough for the panels that need a height of their own, wide enough for
//! those with a least width, 8 % otherwise), the result shown ([`validated`]) and moved by a divider ([`adjusted`]).
//! The functions are paneforge's (`validatePaneGroupLayout`, `adjustLayoutByDelta`, `resizePane`) without collapsible
//! panes, which the web UI does not use.

use std::collections::HashMap;

use crate::layout::{Direction, Node};
use crate::panels::PanelId;

/// Thickness (px) of a divider between panes (`Resizable.Handle`, `w-4`/`h-4`; `HANDLE_PX`).
pub const HANDLE: f32 = 16.0;

/// Smallest pane, in percent of its split (`MIN_SIZE`).
pub const MIN_SHARE: f64 = 8.0;

/// What a divider moves by per arrow key (paneforge's default `keyboardResizeBy`), in percent.
pub const KEY_STEP: f64 = 10.0;

/// Shares closer than this count as equal (paneforge compares to ten decimals).
const EPSILON: f64 = 1e-9;

/// The least height (px) of the panels that keep their content's height (`fitHeights`), as last measured.
pub type FitHeights = HashMap<PanelId, f32>;

/// Least size (px) of a part of the layout along `direction` (vertical: height, horizontal: width): parts stacked in
/// that direction add up, side by side the largest counts (`minSize`).
pub fn min_size(node: &Node, direction: Direction, fit: &FitHeights) -> f32 {
    match node {
        Node::Panel(id) => match direction {
            Direction::Vertical => fit.get(id).copied().unwrap_or(0.0),
            Direction::Horizontal => id.min_width().unwrap_or(0.0),
        },
        Node::Split { direction: own, children, .. } => {
            let parts = children.iter().map(|child| min_size(child, direction, fit));
            if *own == direction {
                parts.sum::<f32>() + HANDLE * (children.len() - 1) as f32
            } else {
                parts.fold(0.0, f32::max)
            }
        }
    }
}

/// The room (px) the panes of a split `size` px long share, without its dividers.
pub fn room(size: f32, panes: usize) -> f32 {
    size - HANDLE * panes.saturating_sub(1) as f32
}

/// Least share (percent) of each pane of a split `size` px long in its direction: enough for what its panels need
/// where the split has room for it ([`MIN_SHARE`] for panes that need nothing), and never more than all of it
/// together (`minShares`).
pub fn min_shares(children: &[Node], direction: Direction, size: f32, fit: &FitHeights) -> Vec<f64> {
    let room = room(size, children.len());
    if room <= 0.0 {
        return vec![MIN_SHARE; children.len()];
    }
    let shares: Vec<f64> = children
        .iter()
        .map(|child| {
            let need = min_size(child, direction, fit);
            if need > 0.0 { f64::from(need) * 100.0 / f64::from(room) } else { MIN_SHARE }
        })
        .collect();
    let total: f64 = shares.iter().sum();
    // Too little room for all: shared out in proportion, the rest scrolls.
    if total > 100.0 { shares.iter().map(|share| share * 100.0 / total).collect() } else { shares }
}

/// A pane's share held between its least share and all of it (`resizePane`).
fn held(size: f64, min: f64) -> f64 {
    if size < min - EPSILON { min } else { size.min(100.0) }
}

fn equal(a: f64, b: f64) -> bool {
    (a - b).abs() < EPSILON
}

/// The shares shown for the stored ones: scaled to 100 and each pane held at its least share, what one gains taken
/// from the first that can give it (`validatePaneGroupLayout`). A pane stored at 0 % (the transport) is thus as
/// large as it needs.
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

/// The shares after moving the divider after pane `handle` by `delta` percent (`adjustLayoutByDelta`): the panes on
/// one side give what they can down to their least shares, the nearest first, and the pane on the other side next
/// to the divider takes it. `layout` is what the drag started from, so the panes follow the pointer back as well.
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
    use crate::layout::{Mode, default_layout, panel, split};

    fn close(a: &[f64], b: &[f64]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
    }

    #[test]
    fn the_transport_is_as_high_as_it_needs_and_the_cue_list_as_wide() {
        let root = default_layout(Mode::Show).root;
        let Node::Split { children, direction, .. } = &root else { panic!() };
        let fit = FitHeights::from([(PanelId::Transport, 116.0)]);
        // 500 px of room: the transport takes 116 of it, the rest only the divider between its stacked panels.
        let mins = min_shares(children, *direction, 500.0 + HANDLE, &fit);
        assert!(close(&mins, &[23.2, 3.2]), "{mins:?}");
        assert!(close(&validated(&[0.0, 100.0], &mins), &[23.2, 76.8]));
        // The cue list plus the divider to the panels beside it.
        assert_eq!(min_size(&root, Direction::Horizontal, &fit), 720.0 + HANDLE);
        assert_eq!(min_size(&root, Direction::Vertical, &fit), 116.0 + 2.0 * HANDLE);
    }

    #[test]
    fn without_room_for_all_the_least_shares_are_shared_out() {
        let children = [panel(PanelId::Cues), panel(PanelId::Cues)];
        let mins = min_shares(&children, Direction::Horizontal, 720.0 + HANDLE, &FitHeights::new());
        assert!(close(&mins, &[50.0, 50.0]), "{mins:?}");
        let none = min_shares(&children, Direction::Horizontal, 0.0, &FitHeights::new());
        assert_eq!(none, [MIN_SHARE, MIN_SHARE]);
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
    fn a_split_lays_out_what_its_parts_need() {
        let stacked =
            split(Direction::Vertical, [(panel(PanelId::Transport), 0.0), (panel(PanelId::Transport), 0.0)]);
        let fit = FitHeights::from([(PanelId::Transport, 100.0)]);
        assert_eq!(min_size(&stacked, Direction::Vertical, &fit), 200.0 + HANDLE);
        assert_eq!(room(116.0, 2), 100.0);
    }
}
