//! The items of a playlist: their order, the next one, and what each takes over from the one before.

use std::time::Instant;

use jq_engine::Held;
use jq_show::{CueId, CueKind, PlaylistItem, RATE_MAX, RATE_MIN, Show};

use super::active::{Carry, Item, Timer, TimerKind, at_end, near_end};
use super::{Runner, secs};
use crate::mirror::{Choice, Skipped};
use crate::notice::{CueName, Notice};
use crate::order::{Order, step_file};

impl Runner {
    /// The item (its index in the playlist) that playlist `cue` plays now, unless it is on its way out.
    pub fn playing_item(&self, cue: CueId) -> Option<usize> {
        let playing = self.active.iter().find(|a| a.cue == cue && !a.stopping)?;
        playing.item.filter(|item| !item.removed).map(|item| item.file)
    }

    /// Before `show` takes the place of the show: finds the items that play in their lists again, if an edit has moved
    /// them there or taken them out.
    pub(super) fn follow_items(&mut self, show: &Show) {
        for a in self.active.iter_mut().chain(&mut self.tails) {
            let Some(item) = a.item.as_mut().filter(|item| !item.removed) else { continue };
            let (Some(was), Some(now)) = (items_of(&self.show, a.cue), items_of(show, a.cue)) else {
                continue;
            };
            let Some(old) = was.get(item.file).filter(|_| was != now) else { continue };
            // Edited where it is.
            if now.get(item.file).is_some_and(|new| new.file == old.file) {
                continue;
            }
            match now.iter().position(|new| new == old) {
                Some(file) => item.file = file,
                // (With as many as before it was given another file.)
                None => item.removed = now.len() < was.len(),
            }
        }
    }

    /// After a playlist item: step `step` (after the gap), the next pass's
    /// first when repeating; past the last item (an edit made it the last, or the cue no playlist) the playlist is over.
    pub(super) fn next_item(&mut self, id: CueId, step: usize, carry: Carry, now: Instant, go: u64) {
        let p = match self.show.cue(id).map(|c| &c.kind) {
            Some(CueKind::Playlist(p)) if step < p.items.len() || p.looping => p,
            _ => return self.playlist_over(id, now, go),
        };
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
        if let Some(told) = self.mirror.skipped(id)
            && !self.skip_as_told(id, told, now)
        {
            return;
        }
        let gap = self.timers.iter().position(|t| t.cue == id && matches!(t.kind, TimerKind::Item { .. }));
        if let Some(i) = gap {
            let t = self.timers.remove(i);
            if let TimerKind::Item { step, carry } = t.kind {
                let paused = t.paused.is_some();
                self.mirror.note(|| Choice::Skipped(id, Skipped::Begins { step, paused }));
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
            let step = item.step + 1;
            self.mirror.note(|| Choice::Skipped(id, Skipped::Begins { step, paused: true }));
            self.next_items_from(id, item.step + 1, a.carry(now), a.go, Some(now), now);
            return;
        }
        let a = &mut self.active[i];
        if let Some(item) = a.item {
            self.mirror.note(|| Choice::Skipped(id, Skipped::Ends(item.step)));
        }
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
        let start = self.mirror.begin(id);
        let drawn = self.drawn.remove(&id);
        let told = self.mirror.orders.remove(&(id, start));
        self.mirror.orders.retain(|(cue, of), _| *cue != id || *of > start);
        let Some(CueKind::Playlist(p)) = self.show.cue(id).map(|c| &c.kind) else { return };
        let drawn = told.into_iter().chain(drawn).find(|order| order.fits(p));
        let order = drawn.or_else(|| Order::draw(p, &mut self.rng));
        if let Some(order) = order {
            self.orders.insert(id, order);
        }
    }

    /// The file the order of playlist `id` has for the step that plays, if that is what plays.
    pub(super) fn file_playing_in_order(&self, id: CueId) -> Option<usize> {
        let playing = self.active.iter().find(|a| a.cue == id && !a.stopping)?;
        let item = playing.item.filter(|item| !item.removed)?;
        step_file(self.orders.get(&id), item.step, item.count).filter(|file| *file == item.file)
    }

    /// The order of playlist `id` came once its item had begun, by another one: what plays gives way to what that step is
    /// by now, from its start.
    pub(super) fn play_as_ordered(&mut self, id: CueId, now: Instant) {
        let Some(i) = self.active.iter().position(|a| a.cue == id && !a.stopping) else { return };
        let Some(item) = self.active[i].item else { return };
        let a = self.active.remove(i);
        self.send(|e| e.stop(a.voice));
        self.next_items_from(id, item.step, a.carry(now), a.go, a.paused_at.map(|_| now), now);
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
        if let Some((next, _)) = near_end(follow) {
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
            let Some(mut item) = item_sound(p, step, file) else { continue };
            let own_pan = item.pan;
            let pan_set = carry.pan.or(carry.pan_by.map(|by| (own_pan + by).clamp(-1.0, 1.0)));
            item.pan = pan_set.unwrap_or(own_pan);
            let mut speed = carry.speed;
            if let Some(by) = carry.rate_by {
                speed.rate = Some((item.speed.rate + by).clamp(RATE_MIN, RATE_MAX));
            }
            // The points at the end wait for the playlist's last item.
            let last = step + 1 == count && !p.looping;
            let follow = self.follow_of(&cue).filter(|_| last);
            let near_end = near_end(follow);
            let lead = near_end.map(|(_, lead)| lead);
            let (name, kept) = (CueName::of(&self.show, &cue), &carry.kept);
            match self.start_sound(id, &item, &name, carry.level, speed, kept, go, lead, None, paused) {
                Ok(()) => {
                    if let Some(a) = self.active.last_mut() {
                        (a.item, a.continues) = (Some(Item { step, file, count, removed: false }), !last);
                        // Live edits compare against the item's own pan.
                        (a.level, a.pan_set, a.pan) = (carry.level, pan_set, own_pan);
                        (a.pan_offset, a.rate_offset) =
                            (carry.pan.is_none() && pan_set.is_some(), carry.rate_by.is_some());
                        (a.follow, a.near_end) = (at_end(follow), near_end);
                    }
                    self.arm();
                    return true;
                }
                Err(e) => self.notices.push(Notice::CueFailed {
                    cue: CueName::of(&self.show, &cue),
                    item: Some(file + 1),
                    error: e,
                }),
            }
        }
        false
    }
}

/// The items of cue `id`, if it is a playlist.
fn items_of(show: &Show, id: CueId) -> Option<&[PlaylistItem]> {
    match show.cue(id).map(|cue| &cue.kind) {
        Some(CueKind::Playlist(p)) => Some(&p.items),
        _ => None,
    }
}

/// Item `file` of a playlist as a sound cue, as it plays at step `step`: with the triggers of that pass. Its gain plays like a normalization offset, below the playlist's volume: it
/// stays through fades and volume edits.
pub(super) fn item_sound(p: &jq_show::PlaylistCue, step: usize, file: usize) -> Option<jq_show::SoundCue> {
    let (offset_db, pan) = item_offset_pan(p, file);
    let pass = step / p.items.len().max(1) + 1;
    let mut item = p.item_on_pass(file, u32::try_from(pass).unwrap_or(u32::MAX))?;
    (item.volume_db, item.normalize_db, item.pan) = (p.volume_db, Some(offset_db), pan);
    Some(item)
}

/// Offset below the playlist's volume (normalization plus the item's gain)
/// and pan of the playlist's item `file`.
pub(super) fn item_offset_pan(p: &jq_show::PlaylistCue, file: usize) -> (f64, f64) {
    let Some(item) = p.items.get(file) else { return (0.0, p.pan) };
    let o = &item.overrides;
    (item.normalize_db.unwrap_or(0.0) + o.gain_db, o.pan.unwrap_or(p.pan))
}
