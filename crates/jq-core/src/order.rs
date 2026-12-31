//! Playing order of playlist cues: the list's or a shuffled one.
//!
//! A playlist counts its items in steps from its start on, through all the
//! passes of a repeating one; the order says which file each step plays. Pass and place are reckoned from the step and
//! the length of the list, so an edit of the list gives the steps new numbers ([`Renumbering`]).

use std::collections::HashMap;

use jq_show::{PlaylistCue, PlaylistItem, Shuffle};

/// Shuffled order of one start of a playlist.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Order {
    /// Files the playlist had when it was drawn.
    count: usize,
    /// Reshuffled every pass (else the one pass repeats).
    per_pass: bool,
    /// File per step: one pass or, reshuffled every pass, the passes drawn
    /// so far.
    files: Vec<usize>,
    /// The steps from … to (exclusive) drawn since [`Order::take_untold`] was last asked.
    untold: Vec<(usize, usize)>,
}

impl Order {
    /// The order a start of `list` plays in; `None` = the list's.
    pub fn draw(list: &PlaylistCue, rng: &mut fastrand::Rng) -> Option<Self> {
        let per_pass = match list.shuffle {
            Shuffle::Off => return None,
            Shuffle::PerStart => false,
            Shuffle::PerPass => list.looping,
        };
        let mut order = Self { count: list.items.len(), per_pass, files: Vec::new(), untold: Vec::new() };
        order.add_pass(rng);
        Some(order)
    }

    /// Drawn for `list` as it is now (an edit of its files or shuffle setting
    /// makes it stale).
    pub fn fits(&self, list: &PlaylistCue) -> bool {
        let per_pass = list.shuffle == Shuffle::PerPass && list.looping;
        !list.shuffle.is_off() && self.count == list.items.len() && self.per_pass == per_pass
    }

    /// Draws further passes until `step` is known.
    pub fn reach(&mut self, step: usize, rng: &mut fastrand::Rng) {
        while self.per_pass && self.count > 0 && self.files.len() <= step {
            self.add_pass(rng);
        }
    }

    /// A fast-forward jumped over `by` steps (whole passes) from the pass that starts at step `from`: that pass plays
    /// again there, as it was drawn; the passes between, which nobody hears, are drawn anew.
    pub fn jump(&mut self, from: usize, by: usize, rng: &mut fastrand::Rng) {
        if !self.per_pass || self.count == 0 {
            return;
        }
        self.reach(from + by + self.count - 1, rng);
        let pass = from..from + self.count;
        self.files.copy_within(pass, from + by);
        // Nobody needs to know the passes between either.
        let (before, after) = (from + self.count, from + by);
        let heard = |(start, end): (usize, usize)| [(start, end.min(before)), (start.max(after), end)];
        let known = std::mem::take(&mut self.untold);
        self.untold = known.into_iter().flat_map(heard).filter(|(start, end)| start < end).collect();
    }

    /// An order somebody else has drawn, as yet without files ([`Order::take`]).
    pub fn told(count: usize, per_pass: bool) -> Self {
        Self { count, per_pass, files: Vec::new(), untold: Vec::new() }
    }

    /// Takes the files told from step `from` on in place of its own. What is missing before them is never played.
    pub fn take(&mut self, from: usize, files: &[usize]) {
        let missing = from.saturating_sub(self.files.len());
        self.files.extend((0..missing).map(|step| step % self.count.max(1)));
        self.files.truncate(from);
        self.files.extend(files.iter().map(|file| (*file).min(self.count.saturating_sub(1))));
        self.untold.clear();
    }

    /// Of as many files, and shuffled as often.
    pub fn is_like(&self, other: &Self) -> bool {
        (self.count, self.per_pass) == (other.count, other.per_pass)
    }

    /// What is played from the pass of step `step` on, as far as it is drawn, and the step it begins with (0 if every pass
    /// is the same). A whole pass, as an edit of the list goes by what came before in it ([`Order::follow`]).
    pub fn known_from(&self, step: usize) -> (usize, Vec<usize>) {
        let pass = step - step % self.count.max(1);
        let from = if self.per_pass { pass.min(self.files.len()) } else { 0 };
        (from, self.files[from..].to_vec())
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn is_per_pass(&self) -> bool {
        self.per_pass
    }

    /// All of it counts as not told yet.
    pub fn tell_all(&mut self) {
        self.untold = vec![(0, self.files.len())];
    }

    /// What was drawn since the last call: files, from which step on.
    pub fn take_untold(&mut self) -> Vec<(usize, Vec<usize>)> {
        let untold = std::mem::take(&mut self.untold);
        untold.into_iter().map(|(from, to)| (from, self.files[from..to].to_vec())).collect()
    }

    /// The list was edited: each pass goes on with the items that are left, in their order, and has the new ones at its
    /// end. That is reckoned alike on two computers, without a word. Passes after `heard` still do not start with the item
    /// just played.
    pub fn follow(&mut self, edit: &ListEdit, heard: usize) {
        // (Drawn for another list: it is not gone by anyway.)
        if self.count != edit.places.len() {
            return;
        }
        let (was, now) = (self.count.max(1), edit.count);
        let mut files = Vec::with_capacity(self.files.len() / was * now);
        for (pass, played) in self.files.chunks(was).enumerate() {
            let from = files.len();
            let mut there = vec![false; now];
            for file in played.iter().filter_map(|file| edit.place(*file)).chain(0..now) {
                if !std::mem::replace(&mut there[file], true) {
                    files.push(file);
                }
            }
            if self.per_pass && pass > heard && from > 0 && now > 1 && files[from - 1] == files[from] {
                files.swap(from, from + 1);
            }
        }
        if !self.per_pass && files.is_empty() {
            files.extend(0..now);
        }
        for (from, to) in &mut self.untold {
            (*from, *to) = (*from / was * now, (to.div_ceil(was) * now).min(files.len()));
        }
        self.untold.retain(|(from, to)| from < to);
        (self.count, self.files) = (now, files);
    }

    /// The files of `passes` passes from pass `from` on, as far as they are drawn.
    pub fn passes(&self, from: usize, passes: usize) -> Vec<usize> {
        self.files.iter().skip(from * self.count).take(passes * self.count).copied().collect()
    }

    fn add_pass(&mut self, rng: &mut fastrand::Rng) {
        let mut pass: Vec<usize> = (0..self.count).collect();
        rng.shuffle(&mut pass);
        // A pass does not start with the item just played.
        if self.count > 1 && self.files.last().is_some_and(|last| pass.first() == Some(last)) {
            pass.swap(0, rng.usize(1..self.count));
        }
        let from = self.files.len();
        self.files.extend(pass);
        match self.untold.last_mut() {
            Some((_, end)) if *end == from => *end = self.files.len(),
            _ => self.untold.push((from, self.files.len())),
        }
    }

    fn file(&self, step: usize) -> Option<usize> {
        match self.per_pass {
            true => self.files.get(step).copied(),
            false => self.files.get(step % self.count.max(1)).copied(),
        }
    }
}

/// The file step `step` of a playlist with `count` files plays, in `order`
/// (`None`, or one drawn for another count: the list's). `None` without files.
pub(crate) fn step_file(order: Option<&Order>, step: usize, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let shuffled = order.filter(|order| order.count == count).and_then(|order| order.file(step));
    Some(shuffled.unwrap_or(step % count))
}

/// Where the items of a playlist are after an edit of its list.
pub(crate) struct ListEdit {
    /// By their places before; `None`: taken out.
    places: Vec<Option<usize>>,
    /// Items in the list now.
    count: usize,
}

impl ListEdit {
    /// `None`: all are where they were, and none was added.
    pub fn between(was: &[PlaylistItem], now: &[PlaylistItem]) -> Option<Self> {
        let start = was.iter().zip(now).take_while(|(old, new)| old == new).count();
        let left = was.len().min(now.len()) - start;
        let ends = was.iter().rev().zip(now.iter().rev()).take(left);
        let end = ends.take_while(|(old, new)| old == new).count();
        let edited = start..was.len() - end;
        let place = |i: usize| match i {
            _ if i < edited.start => Some(i),
            _ if i >= edited.end => Some(i + now.len() - was.len()),
            _ => None,
        };
        let mut places: Vec<Option<usize>> = (0..was.len()).map(place).collect();
        // Between what is the same at both ends: moved, or else with other settings.
        let mut free: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, item) in now.iter().enumerate().take(now.len() - end).skip(start) {
            free.entry(&item.file).or_default().push(i);
        }
        for moved in [true, false] {
            for i in edited.clone().filter(|i| places[*i].is_none()).collect::<Vec<_>>() {
                let Some(free) = free.get_mut(was[i].file.as_str()) else { continue };
                if let Some(at) = free.iter().position(|new| !moved || now[*new] == was[i]) {
                    places[i] = Some(free.remove(at));
                }
            }
        }
        // With as many as before, what is left was given another file.
        if was.len() == now.len() {
            for i in free.into_values().flatten() {
                places[i] = places[i].or(Some(i));
            }
        }
        let stays = was.len() == now.len() && places.iter().enumerate().all(|(i, place)| *place == Some(i));
        (!stays).then_some(Self { places, count: now.len() })
    }

    /// Where the item is now that was at `file`.
    pub fn place(&self, file: usize) -> Option<usize> {
        self.places.get(file).copied().flatten()
    }

    /// Items before.
    pub fn count_before(&self) -> usize {
        self.places.len()
    }

    pub fn count(&self) -> usize {
        self.count
    }
}

/// The numbers the steps of a playlist have after an edit of its list, so that each stays in its pass and what comes after
/// it in the list (or the order) comes next. They go by nothing but the step and the edit: on two computers that play the
/// same they stay the same, also if one of them is an item behind.
#[derive(Clone, Copy)]
pub(crate) struct Renumbering<'a> {
    pub edit: &'a ListEdit,
    /// The order before the edit and after it ([`Order::follow`]); `None`: the list's.
    pub was: Option<&'a Order>,
    pub now: Option<&'a Order>,
}

impl Renumbering<'_> {
    /// The step an item has now; `Err`: it was taken out, and this is the step that comes after it.
    pub fn item(&self, step: usize) -> Result<usize, usize> {
        let (before, count) = (self.edit.count_before(), self.edit.count);
        // (An empty list counts as one of a single item, so that the pass is not lost.)
        let pass = step / before.max(1);
        if count == 0 {
            return Err(pass + 1);
        }
        let first = pass * count;
        let plays =
            |file: usize| (first..first + count).find(|at| step_file(self.now, *at, count) == Some(file));
        // The item, or else the last one before it in this pass that is still there.
        let there = (pass * before..=step)
            .rev()
            .find_map(|at| Some((at, plays(self.edit.place(step_file(self.was, at, before)?)?)?)));
        match there {
            Some((at, now)) if at == step => Ok(now),
            Some((_, now)) => Err(now + 1),
            None => Err(first),
        }
    }

    /// The step that comes next, which was `step`: after the item before it.
    pub fn next(&self, step: usize) -> usize {
        match step.checked_sub(1).map(|before| self.item(before)) {
            None => 0,
            Some(Ok(before)) => before + 1,
            Some(Err(next)) => next,
        }
    }

    /// The step by which a voice is called.
    pub fn name(&self, step: usize) -> usize {
        self.item(step).unwrap_or_else(|next| next)
    }

    /// The item step `step` plays now.
    pub fn file(&self, step: usize) -> Option<usize> {
        step_file(self.now, step, self.edit.count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(count: usize, shuffle: Shuffle, looping: bool) -> PlaylistCue {
        PlaylistCue { shuffle, looping, ..PlaylistCue::new((0..count).map(|i| format!("{i}.wav")).collect()) }
    }

    fn pass(order: &Order, pass: usize, count: usize) -> Vec<usize> {
        (pass * count..(pass + 1) * count).map(|step| step_file(Some(order), step, count).unwrap()).collect()
    }

    fn sorted(mut files: Vec<usize>) -> Vec<usize> {
        files.sort_unstable();
        files
    }

    /// A jump over whole passes finds the pass it jumped from where it lands.
    #[test]
    fn a_jump_plays_the_pass_again_where_it_lands() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut order = Order::draw(&list(4, Shuffle::PerPass, true), &mut rng).unwrap();
        order.reach(8, &mut rng);
        let third = pass(&order, 2, 4);
        order.jump(8, 400, &mut rng);
        assert_eq!(pass(&order, 102, 4), third);
    }

    /// Somebody who takes what is told as it is drawn plays the same, also after a jump, and gets little of it.
    #[test]
    fn what_is_told_makes_the_same_order() {
        let mut rng = fastrand::Rng::with_seed(7);
        let mut order = Order::draw(&list(4, Shuffle::PerPass, true), &mut rng).unwrap();
        let mut told = Order::told(order.count(), order.is_per_pass());
        let mut tell = |order: &mut Order| {
            let drawn = order.take_untold();
            drawn.iter().for_each(|(from, files)| told.take(*from, files));
            (told.clone(), drawn.into_iter().map(|(_, files)| files.len()).sum::<usize>())
        };
        assert_eq!(tell(&mut order), (order.clone(), 4));
        order.reach(11, &mut rng);
        assert_eq!(tell(&mut order), (order.clone(), 8));
        assert_eq!(tell(&mut order).1, 0);
        order.reach(15, &mut rng);
        order.jump(12, 4000, &mut rng);
        let (told, count) = tell(&mut order);
        assert!(count <= 12, "{count}");
        assert!([0, 1, 2, 3, 1003].iter().all(|at| pass(&told, *at, 4) == pass(&order, *at, 4)));
        // Begun again from the start.
        order.tell_all();
        let mut late = Order::told(4, true);
        order.take_untold().iter().for_each(|(from, files)| late.take(*from, files));
        assert_eq!(late, order);
    }

    #[test]
    fn off_plays_the_list_order() {
        let mut rng = fastrand::Rng::with_seed(1);
        assert_eq!(Order::draw(&list(3, Shuffle::Off, true), &mut rng), None);
        let steps: Vec<_> = (0..5).map(|step| step_file(None, step, 3).unwrap()).collect();
        assert_eq!(steps, [0, 1, 2, 0, 1]);
        assert_eq!(step_file(None, 0, 0), None);
    }

    #[test]
    fn per_start_repeats_one_pass() {
        let mut rng = fastrand::Rng::with_seed(1);
        let shuffled = list(8, Shuffle::PerStart, true);
        let mut order = Order::draw(&shuffled, &mut rng).unwrap();
        order.reach(40, &mut rng);
        let first = pass(&order, 0, 8);
        assert_eq!(sorted(first.clone()), (0..8).collect::<Vec<_>>(), "every item once");
        assert_ne!(first, (0..8).collect::<Vec<_>>(), "shuffled");
        assert_eq!(pass(&order, 1, 8), first);
        assert_eq!(pass(&order, 4, 8), first);
    }

    #[test]
    fn per_pass_reshuffles_without_playing_an_item_twice_in_a_row() {
        let mut rng = fastrand::Rng::with_seed(7);
        let shuffled = list(8, Shuffle::PerPass, true);
        let mut order = Order::draw(&shuffled, &mut rng).unwrap();
        order.reach(8 * 50, &mut rng);
        let passes: Vec<_> = (0..50).map(|number| pass(&order, number, 8)).collect();
        for files in &passes {
            assert_eq!(sorted(files.clone()), (0..8).collect::<Vec<_>>());
        }
        assert!(passes.windows(2).any(|pair| pair[0] != pair[1]), "reshuffled");
        for pair in passes.windows(2) {
            assert_ne!(pair[0].last(), pair[1].first());
        }
        // Two items: the passes alternate.
        let mut two = Order::draw(&list(2, Shuffle::PerPass, true), &mut rng).unwrap();
        two.reach(20, &mut rng);
        for step in 1..20 {
            assert_ne!(step_file(Some(&two), step, 2), step_file(Some(&two), step - 1, 2));
        }
    }

    /// Whatever is done to a list, each step stays in its pass, and what came after an item still does, whichever item
    /// plays: so it does not matter that two computers are an item apart just then.
    #[test]
    fn an_edit_keeps_the_pass_and_what_comes_next() {
        let mut rng = fastrand::Rng::with_seed(5);
        for round in 0..3000 {
            let shuffle = [Shuffle::Off, Shuffle::PerStart, Shuffle::PerPass][round % 3];
            let was = list(rng.usize(1..7), shuffle, true);
            let mut now = was.clone();
            let (from, to) = (rng.usize(..was.items.len()), rng.usize(..was.items.len()));
            match rng.usize(..3) {
                0 => now.items.insert(to, PlaylistItem::new("new.wav")),
                1 => drop(now.items.remove(from)),
                _ => {
                    let item = now.items.remove(from);
                    now.items.insert(to, item);
                }
            }
            let Some(edit) = ListEdit::between(&was.items, &now.items) else {
                assert_eq!(was, now);
                continue;
            };
            let order_was = Order::draw(&was, &mut rng).map(|mut order| {
                order.reach(5 * was.items.len(), &mut rng);
                order
            });
            let mut order = order_was.clone();
            // (All of it counts as heard, so no pass is changed to begin with another item.)
            order.iter_mut().for_each(|order| order.follow(&edit, usize::MAX));
            assert!(order.as_ref().is_none_or(|order| order.fits(&now) || now.items.is_empty()));
            let steps = Renumbering { edit: &edit, was: order_was.as_ref(), now: order.as_ref() };
            let (before, count) = (was.items.len(), now.items.len());
            let file = |step| steps.file(step).map(|file| &now.items[file]);
            for step in 0..4 * before {
                let played = &was.items[step_file(order_was.as_ref(), step, before).unwrap()];
                match steps.item(step) {
                    Ok(now_at) => {
                        assert_eq!(file(now_at), Some(played));
                        assert_eq!(now_at / count, step / before, "its pass");
                        assert_eq!(steps.next(step + 1), now_at + 1);
                    }
                    Err(next) => {
                        assert!(!now.items.contains(played));
                        assert_eq!(steps.next(step + 1), next);
                        // What is left comes in the order it would have.
                        if count > 0 && !next.is_multiple_of(count) {
                            let after = (step + 1..4 * before).find_map(|step| steps.item(step).ok());
                            assert_eq!(Some(next), after);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn items_are_found_again_after_an_edit() {
        let items = |names: &str| names.chars().map(PlaylistItem::new).collect::<Vec<_>>();
        let places =
            |was: &str, now: &str| ListEdit::between(&items(was), &items(now)).map(|edit| edit.places);
        assert_eq!(places("abc", "abc"), None);
        assert_eq!(places("abc", "abxc"), Some(vec![Some(0), Some(1), Some(3)]));
        assert_eq!(places("abc", "ac"), Some(vec![Some(0), None, Some(1)]));
        assert_eq!(places("abc", "cab"), Some(vec![Some(1), Some(2), Some(0)]));
        assert_eq!(places("aab", "ab"), Some(vec![Some(0), None, Some(1)]), "one of two alike");
        assert_eq!(places("abc", "axc"), None, "given another file where it is");
        assert_eq!(places("ab", ""), Some(vec![None, None]));
        assert_eq!(places("", "ab"), Some(vec![]));
        // With other settings it is still the same item, but a moved one is found first.
        let (was, mut now) = (items("aab"), items("aab"));
        now[0].overrides.gain_db = -3.0;
        assert!(ListEdit::between(&was, &now).is_none());
        now.swap(0, 1);
        assert!(ListEdit::between(&was, &now).is_none(), "no telling them apart");
    }

    /// Of two items one is taken out, and the pass to come would begin with the one just played.
    #[test]
    fn a_shuffled_pass_after_an_edit_does_not_begin_with_the_item_just_played() {
        let was = list(3, Shuffle::PerPass, true);
        let mut now = was.clone();
        now.items.pop();
        let edit = ListEdit::between(&was.items, &now.items).unwrap();
        let mut order = Order::told(3, true);
        order.take(0, &[1, 0, 2, 0, 2, 1]);
        let mut heard = order.clone();
        order.follow(&edit, 0);
        assert_eq!(order.files, [1, 0, 1, 0]);
        // Not in a pass that plays already.
        heard.follow(&edit, 1);
        assert_eq!(heard.files, [1, 0, 0, 1]);
    }

    #[test]
    fn a_stale_order_is_recognized_and_falls_back() {
        let mut rng = fastrand::Rng::with_seed(3);
        let order = Order::draw(&list(4, Shuffle::PerPass, true), &mut rng).unwrap();
        assert!(order.fits(&list(4, Shuffle::PerPass, true)));
        assert!(!order.fits(&list(5, Shuffle::PerPass, true)));
        assert!(!order.fits(&list(4, Shuffle::PerStart, true)));
        assert!(!order.fits(&list(4, Shuffle::Off, true)));
        assert!(Order::draw(&list(4, Shuffle::PerPass, false), &mut rng).unwrap().fits(&list(
            4,
            Shuffle::PerStart,
            false
        )));
        assert_eq!(step_file(Some(&order), 2, 3), Some(2), "drawn for another count: the list's");
    }
}
