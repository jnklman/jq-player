//! Playing order of playlist cues: the list's or a shuffled one.
//!
//! A playlist counts its items in steps from its start on, through all the
//! passes of a repeating one; the order says which file each step plays.

use jq_show::{PlaylistCue, Shuffle};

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

    /// What is played from step `step` on, as far as it is drawn, and the step it begins with (0 if every pass is the
    /// same).
    pub fn known_from(&self, step: usize) -> (usize, Vec<usize>) {
        let from = if self.per_pass { step.min(self.files.len()) } else { 0 };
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
