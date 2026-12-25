//! Where each row of the list is: its height, the scene marker stuck over the top, and how far the list scrolls to show
//! a row.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{Pixels, Size, px, size};
use jq_show::{Cue, CueId, CueKind};

use super::grid::{BOTTOM, CUE_ROW, SCENE_ROW};
use super::rows::{self, Nesting, Rows};

/// A row's height.
pub(super) fn row_height(cue: &Cue) -> f32 {
    if cue.is_scene() { SCENE_ROW } else { CUE_ROW }
}

/// In [`Places::order`], the row that is no cue of the list: where audio files dragged over the list would go.
pub(super) const FILES: usize = usize::MAX;

/// The rows' places, from the rows alone; built again with each new view or group opened or closed, and while rows are
/// shown in another order (a drag, a drop waiting for the show's answer). Rows are counted as shown (`order`), the end
/// row last.
pub(super) struct Places {
    pub(super) revision: (u64, u64),
    /// Shown in another order than the rows'.
    pub(super) reordered: bool,
    /// The row of each place shown, in order.
    pub(super) order: Vec<usize>,
    /// Where each row is shown (`None`: hidden, a dragged group's other cues).
    pub(super) shown: Vec<Option<usize>>,
    /// The rows shown.
    pub(super) count: usize,
    pub(super) sizes: Rc<Vec<Size<Pixels>>>,
    /// Where each place starts, the end row's included.
    pub(super) tops: Vec<f32>,
    /// The places of scene markers.
    scenes: Vec<usize>,
    /// Where each place is among open groups, as shown (a row being dragged or moved as where it goes).
    pub(super) nesting: Vec<Nesting>,
    pub(super) rows: Rc<Rows>,
}

impl Places {
    /// `depths`: rows shown at another depth than their own (where they go); `files`: the depth of the row standing for
    /// files.
    pub(super) fn of(
        rows: &Rc<Rows>,
        order: Option<Vec<usize>>,
        depths: &HashMap<CueId, usize>,
        files: usize,
        revision: (u64, u64),
    ) -> Self {
        let list = &rows.cues;
        let reordered = order.is_some();
        let order = order.unwrap_or_else(|| (0..list.len()).collect());
        let mut shown = vec![None; list.len()];
        for (at, &i) in order.iter().enumerate().filter(|&(_, &i)| i != FILES) {
            shown[i] = Some(at);
        }
        let height = |i: usize| if i == FILES { CUE_ROW } else { row_height(&list[i]) };
        let heights: Vec<f32> =
            order.iter().map(|&i| height(i)).chain(std::iter::once(CUE_ROW + BOTTOM)).collect();
        let mut tops = Vec::with_capacity(heights.len());
        let mut top = 0.0;
        for height in &heights {
            tops.push(top);
            top += height;
        }
        let depth: Vec<usize> = order
            .iter()
            .map(|&i| match i {
                FILES => files,
                i => depths.get(&list[i].id).copied().unwrap_or(rows.depth[i]),
            })
            .collect();
        let nesting = order
            .iter()
            .enumerate()
            .map(|(at, &i)| {
                let below = depth.get(at + 1).copied().unwrap_or(0);
                let open = i != FILES && rows.open[i];
                Nesting {
                    depth: depth[at],
                    group: (i != FILES && matches!(list[i].kind, CueKind::Group(_))).then_some(open),
                    opens: open && below > depth[at],
                    ends: depth[at].saturating_sub(below),
                }
            })
            .collect();
        Self {
            revision,
            reordered,
            count: order.len(),
            sizes: Rc::new(heights.iter().map(|&height| size(px(0.0), px(height))).collect()),
            tops,
            scenes: order
                .iter()
                .enumerate()
                .filter(|&(_, &i)| i != FILES && list[i].is_scene())
                .map(|(at, _)| at)
                .collect(),
            shown,
            order,
            nesting,
            rows: rows.clone(),
        }
    }

    /// The place the cue `id` is shown at.
    pub(super) fn place_of(&self, id: CueId) -> Option<usize> {
        self.shown.get(self.rows.position(id)?).copied().flatten()
    }

    pub(super) fn height(&self, i: usize) -> f32 {
        self.sizes.get(i).map_or(0.0, |size| f32::from(size.height))
    }

    pub(super) fn total(&self) -> f32 {
        self.tops.last().map_or(0.0, |top| top + self.height(self.tops.len() - 1))
    }

    /// The row of the nearest cue above (`down` false) or below place `at` in its list as shown, past scene markers and
    /// the cues of open groups; none past the row standing for files or out of the list.
    pub(super) fn neighbour(&self, at: usize, down: bool) -> Option<usize> {
        let depth = self.nesting.get(at)?.depth;
        // Some(found or none): the walk ends; None: past it.
        let step = |place: usize| {
            let i = self.order[place];
            match self.nesting[place].depth {
                deeper if deeper > depth => None,
                shallower if shallower < depth => Some(None),
                _ if i == FILES => Some(None),
                _ if self.rows.cues[i].is_scene() => None,
                _ => Some(Some(i)),
            }
        };
        if down { (at + 1..self.count).find_map(step) } else { (0..at).rev().find_map(step) }?
    }

    /// Whether a chain runs past the scene marker at place `at` as shown, and whether its next cue waits.
    pub(super) fn through(&self, at: usize, now: &rows::Context) -> Option<bool> {
        now.chain_past(self.neighbour(at, false), self.neighbour(at, true))
    }

    /// Whether place `at` shows a scene marker.
    pub(super) fn is_scene_at(&self, at: usize) -> bool {
        self.order.get(at).is_some_and(|&i| i != FILES && self.rows.cues[i].is_scene())
    }

    /// What covers the top of the list where row `i` ends up there: the nearest scene marker above a cue's row, stuck.
    pub(super) fn cover(&self, i: usize) -> f32 {
        let above = self.scenes.partition_point(|&scene| scene < i);
        if self.scenes.contains(&i) || above == 0 { 0.0 } else { SCENE_ROW }
    }

    /// The scene marker stuck over the top at `scrolled` (how far the list is scrolled down): its row, where it is
    /// drawn and how far its chain line is drawn back.
    pub(super) fn stuck(&self, scrolled: f32) -> Option<(usize, f32, f32)> {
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

/// How far to scroll so a row at `top` (in the viewport) of `height` is wholly in view: 0 if it is, negative upwards.
/// `cover` is hidden at the top, `below` kept free under the row where the list is tall enough, `air` above it.
pub(super) fn scroll_delta(top: f32, height: f32, viewport: f32, cover: f32, below: f32, air: f32) -> f32 {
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
