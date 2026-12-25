//! The items of a playlist: their order, the next one, and what each takes over from the one before.

use std::time::Instant;

use jq_engine::Held;
use jq_show::{CueId, CueKind, FollowWhen, RATE_MAX, RATE_MIN};

use super::active::{Carry, Item, Timer, TimerKind, at_end};
use super::{MAX_SECS, Runner, secs};
use crate::notice::{CueName, Notice};
use crate::order::{Order, step_file};

impl Runner {
    /// The item (its index in the playlist) that playlist `cue` plays now, unless it is on its way out.
    pub fn playing_item(&self, cue: CueId) -> Option<usize> {
        self.active.iter().find(|a| a.cue == cue && !a.stopping).and_then(|a| a.item).map(|item| item.file)
    }

    /// After a playlist item: step `step` (after the gap), the next pass's
    /// first when repeating; past the last item the playlist is done.
    pub(super) fn next_item(&mut self, id: CueId, step: usize, carry: Carry, now: Instant, go: u64) {
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return };
        if step >= p.items.len() && !p.looping {
            return;
        }
        if p.gap > 0.0 {
            let at = now + secs(p.gap);
            self.add_timer(now, Timer::new(at, id, TimerKind::Item { step, carry }, id, go));
        } else {
            self.next_items_from(id, step, carry, go, None, now);
        }
    }

    /// [`super::Action::NextItem`]: fades out the item playlist `id` plays (its
    /// end starts the next one after the gap), or ends its gap now. Paused,
    /// the next item starts at once, paused at its start.
    pub(super) fn skip_item(&mut self, id: CueId, now: Instant) {
        let gap = self.timers.iter().position(|t| t.cue == id && matches!(t.kind, TimerKind::Item { .. }));
        if let Some(i) = gap {
            let t = self.timers.remove(i);
            if let TimerKind::Item { step, carry } = t.kind {
                self.next_items_from(id, step, carry, t.go, t.paused.map(|_| now), now);
            }
            return;
        }
        let Some(i) = self.active.iter().position(|a| {
            a.cue == id && a.item.is_some() && a.continues && (!a.stopping || a.paused_at.is_some())
        }) else {
            return;
        };
        if self.active[i].paused_at.is_some() {
            // Its voice is silent already: it ends at once, and so does the gap.
            let a = self.active.remove(i);
            self.send(|e| e.stop(a.voice));
            let Some(item) = a.item else { return };
            self.next_items_from(id, item.step + 1, a.carry(), a.go, Some(now), now);
            return;
        }
        let a = &mut self.active[i];
        // Stopping, so that a reset or "fade to" leaves the fade alone.
        let (voice, fade) = (a.voice, secs(a.fade_out));
        a.fade_to_stop(fade, now);
        self.take_over(voice, Held::Gain);
        if !fade.is_zero() {
            let c = self.curve(&self.settings.fade_all_curve);
            self.send(|e| e.fade_out(voice, fade, c));
        } else {
            self.send(|e| e.stop(voice));
        }
    }

    /// Makes the shuffled orders reproducible.
    #[cfg(test)]
    pub(crate) fn seed_shuffle(&mut self, seed: u64) {
        self.rng = fastrand::Rng::with_seed(seed);
        self.drawn.clear();
        self.arm();
    }

    /// A playlist starts: shuffled, in the order drawn for it (or a new one).
    pub(super) fn begin_order(&mut self, id: CueId) {
        self.orders.remove(&id);
        let drawn = self.drawn.remove(&id);
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return };
        let order = drawn.filter(|order| order.fits(p)).or_else(|| Order::draw(p, &mut self.rng));
        if let Some(order) = order {
            self.orders.insert(id, order);
        }
    }

    /// Goes on with a playlist's items from step `from` on, as
    /// [`Runner::start_items_from`]; if none can start, the playlist is over
    /// (a broken cue must not break the chain).
    pub(super) fn next_items_from(
        &mut self,
        id: CueId,
        from: usize,
        carry: Carry,
        go: u64,
        paused: Option<Instant>,
        now: Instant,
    ) {
        if self.start_items_from(id, from, carry, go, paused) {
            return;
        }
        self.playlist_over(id, now, go);
    }

    /// The playlist ended before its last item: that one would have carried
    /// the next cue waiting for the end, so it starts (or its wait) here.
    pub(super) fn playlist_over(&mut self, id: CueId, now: Instant, go: u64) {
        let follow = self.show.cue(id).and_then(|cue| self.follow_of(cue));
        if let Some((next, FollowWhen::BeforeEnd { .. })) = follow {
            self.trigger(next, now, false, go);
        } else if let Some(next) = at_end(follow) {
            self.start_next(id, next, now, now, go);
        }
    }

    /// Starts the first playable item from step `from` on; a broken file is
    /// reported and skipped. Returns false if none could start. `paused`:
    /// it starts paused (since then), silent at its start.
    pub(super) fn start_items_from(
        &mut self,
        id: CueId,
        from: usize,
        carry: Carry,
        go: u64,
        paused: Option<Instant>,
    ) -> bool {
        let Some(cue) = self.show.cue(id).cloned() else { return false };
        let CueKind::Playlist(p) = &cue.kind else { return false };
        let count = p.items.len();
        // Far enough for the items tried here and the next one armed.
        if let Some(order) = self.orders.get_mut(&id) {
            order.reach(from + 2 * count, &mut self.rng);
        }
        let tries = if p.looping { count } else { count.saturating_sub(from) };
        for step in from..from + tries {
            let Some(file) = step_file(self.orders.get(&id), step, count) else { break };
            let Some(mut item) = p.item(file) else { continue };
            // The item's gain plays like a normalization offset, below the
            // playlist's volume: it stays through fades and volume edits.
            let (offset_db, own_pan) = item_offset_pan(p, file);
            (item.volume_db, item.normalize_db) = (p.volume_db, Some(offset_db));
            let pan_set = carry.pan.or(carry.pan_by.map(|by| (own_pan + by).clamp(-1.0, 1.0)));
            item.pan = pan_set.unwrap_or(own_pan);
            let mut speed = carry.speed;
            if let Some(by) = carry.rate_by {
                speed.rate = Some((item.speed.rate + by).clamp(RATE_MIN, RATE_MAX));
            }
            // The points at the end wait for the playlist's last item.
            let last = step + 1 == count && !p.looping;
            let follow = self.follow_of(&cue).filter(|_| last);
            let near_end = match follow {
                Some((next, FollowWhen::BeforeEnd { secs })) => Some((next, secs.clamp(0.0, MAX_SECS))),
                _ => None,
            };
            let lead = near_end.map(|(_, lead)| lead);
            let (name, live) = (CueName::of(&cue), &carry.sends);
            match self.start_sound(id, &item, &name, carry.level, speed, live, go, lead, None, paused) {
                Ok(()) => {
                    if let Some(a) = self.active.last_mut() {
                        (a.item, a.continues) = (Some(Item { step, file, count }), !last);
                        // Live edits compare against the item's own pan.
                        (a.level, a.pan_set, a.pan) = (carry.level, pan_set, own_pan);
                        (a.pan_offset, a.rate_offset) =
                            (carry.pan.is_none() && pan_set.is_some(), carry.rate_by.is_some());
                        a.near_end = near_end;
                        if let Some(next) = at_end(follow) {
                            a.follow = Some(next);
                        }
                    }
                    self.arm();
                    return true;
                }
                Err(e) => self.notices.push(Notice::CueFailed {
                    cue: CueName::of(&cue),
                    item: Some(file + 1),
                    error: e,
                }),
            }
        }
        false
    }
}

/// Offset below the playlist's volume (normalization plus the item's gain)
/// and pan of the playlist's item `file`.
pub(super) fn item_offset_pan(p: &jq_show::PlaylistCue, file: usize) -> (f64, f64) {
    let Some(item) = p.items.get(file) else { return (0.0, p.pan) };
    let o = &item.overrides;
    (item.normalize_db.unwrap_or(0.0) + o.gain_db, o.pan.unwrap_or(p.pan))
}
