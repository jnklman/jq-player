//! An edit of a playlist's list while it plays: its steps get the numbers they would have, had the list always been as it
//! is now ([`Renumbering`]). So the pass stays, and the item after the one that plays comes next.
//!
//! All that knows an item by its step goes along here: voices, waits, orders, what an oops brings back, commands not yet
//! taken, and the last report of another computer. Between two computers nothing is told of it. Both renumber alike by
//! the edit, a command told after it has the new numbers, and a report only counts for the same show.

use jq_show::{CueId, CueKind, PlaylistItem, Show};

use super::Runner;
use super::active::{Item, Timer, TimerKind};
use crate::mirror::{ToldItem, ToldVoice};
use crate::order::{ListEdit, Renumbering};

impl Runner {
    /// Before `show` takes the place of the show: all that plays or is to come of a playlist follows its list.
    pub(super) fn follow_items(&mut self, show: &Show) {
        let playing = self.active.iter().chain(&self.tails).filter(|a| a.item.is_some()).map(|a| a.cue);
        let waiting = self.timers.iter().filter(|timer| timer.is_of_item()).map(|timer| timer.cue);
        let kept = self.undo.lists().chain(self.repairs.lists());
        let mut lists: Vec<CueId> = playing.chain(waiting).chain(kept).collect();
        lists.sort_unstable();
        lists.dedup();
        for list in lists {
            if let (Some(was), Some(now)) = (items_of(&self.show, list), items_of(show, list))
                && let Some(edit) = ListEdit::between(was, now)
            {
                // (Out of the borrowed show.)
                let was = was.to_vec();
                self.renumber(list, &edit, &was, now);
            }
        }
    }

    fn renumber(&mut self, list: CueId, edit: &ListEdit, was: &[PlaylistItem], now: &[PlaylistItem]) {
        // The pass that is heard: of what comes next, that of the item before.
        let voices = self.active.iter().filter(|a| a.cue == list).filter_map(|a| a.item);
        let steps = voices.map(|item| item.next()).chain(
            self.timers.iter().filter(|timer| timer.cue == list).filter_map(|timer| match timer.kind {
                TimerKind::Item { step, .. } => Some(step),
                _ => None,
            }),
        );
        let heard = steps.max().unwrap_or_default().saturating_sub(1) / was.len().max(1);
        let before = self.orders.get(&list).cloned();
        if let Some(order) = self.orders.get_mut(&list) {
            order.follow(edit, heard);
        }
        let steps = Renumbering { edit, was: before.as_ref(), now: self.orders.get(&list) };
        for a in self.active.iter_mut().chain(&mut self.tails).filter(|a| a.cue == list) {
            let Some(item) = &mut a.item else { continue };
            let played = was.get(item.file).filter(|_| !item.removed);
            let taken_out = a.taken_out.take().or_else(|| played.cloned().map(Box::new));
            item.renumber(&steps, |file| now.get(file) == taken_out.as_deref());
            a.taken_out = taken_out.filter(|_| item.removed);
        }
        for timer in self.timers.iter_mut().filter(|timer| timer.cue == list) {
            timer.renumber(&steps);
        }
        let start = self.mirror.begun.get(&list).copied().unwrap_or_default();
        for told in &mut self.mirror.told {
            told.renumber(list, &steps);
            told.redraw(list, start, &steps);
        }
        self.repairs.renumber(list, &steps, start, heard);
        self.undo.renumber(list, edit, now, &self.media);
    }
}

impl Item {
    /// `is_it`: whether the item now at a place of the list is this one, which was taken out before.
    fn renumber(&mut self, steps: &Renumbering<'_>, is_it: impl Fn(usize) -> bool) {
        self.count = steps.edit.count();
        if self.removed {
            self.step = steps.next(self.step);
            if let Some(file) = steps.file(self.step).filter(|file| is_it(*file)) {
                (self.file, self.removed) = (file, false);
            }
            return;
        }
        let step = steps.item(self.step);
        match steps.edit.place(self.file) {
            Some(file) => (self.file, self.step) = (file, step.unwrap_or_else(|next| next.saturating_sub(1))),
            None => (self.removed, self.step) = (true, step.map_or_else(|next| next, |step| step + 1)),
        }
    }
}

impl ToldVoice {
    /// See [`Item::renumber`].
    pub(super) fn renumber(&mut self, steps: &Renumbering<'_>, is_it: impl Fn(usize) -> bool) {
        let (Some(step), Some(told)) = (self.name.1, self.item) else { return };
        let mut item = Item { step, file: told.file, count: told.count, removed: told.removed };
        item.renumber(steps, is_it);
        self.name.1 = Some(item.step);
        self.item = Some(ToldItem { file: item.file, count: item.count, removed: item.removed });
    }
}

impl Timer {
    /// It is the gap before an item of a playlist.
    pub(super) fn is_of_item(&self) -> bool {
        matches!(self.kind, TimerKind::Item { .. })
    }

    pub(super) fn renumber(&mut self, steps: &Renumbering<'_>) {
        if let TimerKind::Item { step, .. } = &mut self.kind {
            *step = steps.next(*step);
        }
    }
}

/// The items of cue `id`, if it is a playlist.
fn items_of(show: &Show, id: CueId) -> Option<&[PlaylistItem]> {
    match show.cue(id).map(|cue| &cue.kind) {
        Some(CueKind::Playlist(list)) => Some(&list.items),
        _ => None,
    }
}
