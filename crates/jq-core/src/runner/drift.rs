//! Keeping what plays here where another computer has it, whose sound card runs by a clock of its own ([`Drift`]): a voice
//! that is ahead or behind is read a little slower or faster until it is not, and the difference of the clocks, once it is
//! known, is made up for from the first frame of each voice. It knows neither runner nor engine: it is told how far each
//! voice is off, some times a second, and says what to do about it. Times are seconds from any moment, those off are above
//! 0 where the voice here is ahead.

use std::collections::VecDeque;

use jq_engine::{MAX_CORRECTION, VoiceId};

/// Most a voice is read faster or slower.
pub(super) const MOST: f64 = MAX_CORRECTION as f64;
/// How long it takes to get from one speed to another.
pub(super) const GLIDE: f64 = 0.25;
/// What is off is made up for in about this time, faster at first.
pub(super) const PULL: f64 = 6.0;
/// Reports that count for where a voice is: the one in the middle, so that some may be wrong. A stretched one is told
/// in steps of the stretcher's blocks, and moves late.
const REPORTS: usize = 9;
const REPORTS_STRETCHED: usize = 17;
/// Reports before a voice is shifted, which all have to say the same, and before its speed is changed.
const FEWEST: usize = 3;
const FEWEST_FOR_SPEED: usize = 5;
/// A voice is moved once it is off by so much, until it is off by no more than the second.
const NEAR: (f64, f64) = (0.0015, 0.0003);
const NEAR_STRETCHED: (f64, f64) = (0.003, 0.0006);
/// Clocks that differ by less count as the same, so that nothing is done where they are, and by less than the second if they
/// did not before.
const SAME_CLOCK: (f64, f64) = (12e-6, 6e-6);
/// How sure that has to be: so many seconds, by the root of the squares of the times it was found over.
const SURE: f64 = 0.006;
/// A change of the speed by less is not worth it.
const STEP: f64 = 5e-6;
/// A voice off by more is shifted at once.
pub(super) const FAR: f64 = 0.05;
/// So close together have to be the reports that say so.
const AGREE: f64 = 0.015;
/// So long after a shift nothing counts, until all that is told is from after it.
const SHIFTS: f64 = 1.0;
/// After so many that did not help there are no more, until the voice has been nearer than this.
const TRIES: usize = 3;
const HELPED: f64 = 0.02;
/// A voice that is suddenly elsewhere by more (after a gap in the sound of one of the two) says nothing of the clocks.
const JUMP: f64 = 0.004;
/// Without a report for so long, nobody is followed any more.
const LAPSES: f64 = 3.0;
/// What was more than about this long ago says little of the clocks.
const MEMORY: f64 = 60.0;
/// How sure the difference of the clocks has to be: a few seconds of one voice do not say much. (As if it had been found
/// to be 0 before, give or take 100 ppm.)
const DOUBT: f64 = 400.0;
/// How sure what voices said that are gone can be at most.
const KEPT: f64 = 100_000.0;

/// What came one after the other lies along a line, whose slope this finds; the older it is, the less it counts.
#[derive(Clone, Copy, Debug, Default)]
struct Line {
    weight: f64,
    time: f64,
    off: f64,
    /// Sums of the squares of the times, and of times and values, both from their means.
    spread: f64,
    rise: f64,
    last: f64,
}

impl Line {
    fn add(&mut self, time: f64, off: f64) {
        if self.weight > 0.0 {
            let keeps = (-(time - self.last).max(0.0) / MEMORY).exp();
            for sum in [&mut self.weight, &mut self.spread, &mut self.rise] {
                *sum *= keeps;
            }
        }
        self.last = time;
        self.weight += 1.0;
        let (from_time, from_off) = (time - self.time, off - self.off);
        self.time += from_time / self.weight;
        self.off += from_off / self.weight;
        self.spread += from_time * (time - self.time);
        self.rise += from_time * (off - self.off);
    }
}

/// The speed a voice was told to go to, and how far all of it has brought it.
#[derive(Clone, Copy, Debug)]
struct Course {
    from: f64,
    to: f64,
    since: f64,
    sum: f64,
}

impl Course {
    fn at(&self, time: f64) -> f64 {
        let share = ((time - self.since) / GLIDE).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * share
    }

    /// Seconds it has gained by then.
    fn gained(&self, time: f64) -> f64 {
        let gone = (time - self.since).max(0.0);
        let glides = gone.min(GLIDE);
        self.sum + (self.from + self.at(self.since + glides)) / 2.0 * glides + self.to * (gone - glides)
    }

    fn turn(&mut self, to: f64, time: f64) {
        *self = Self { from: self.at(time), to, since: time, sum: self.gained(time) };
    }
}

struct Followed {
    voice: VoiceId,
    stretched: bool,
    course: Course,
    /// When it was off by how much, without what the correction has done to it.
    reports: VecDeque<(f64, f64)>,
    line: Line,
    /// It is on its way to where it should be.
    pulled: bool,
    /// Nothing counts until then.
    deaf_until: f64,
    shifts: usize,
}

impl Followed {
    /// How far it is off at `time`, if the clocks differ by `drift`.
    fn off(&self, time: f64, drift: f64) -> f64 {
        middle(self.reports.iter().map(|(at, off)| off + drift * (time - at))) + self.course.gained(time)
    }

    fn begin_anew(&mut self) {
        self.reports.clear();
        self.line = Line::default();
    }
}

fn middle(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    match values.len() {
        0 => 0.0,
        count if count % 2 == 0 => (values[half - 1] + values[half]) / 2.0,
        _ => values[half],
    }
}

/// What is to be done to a voice.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Wanted {
    /// Read it by this share faster from now on, gliding there within [`GLIDE`].
    pub(super) share: Option<f64>,
    /// Shift it by so many seconds of listening (then call [`Drift::shifted`]).
    pub(super) shift: Option<f64>,
}

#[derive(Default)]
pub(super) struct Drift {
    voices: Vec<Followed>,
    /// What voices that are gone, or were moved, have said of the clocks: spread and rise of their lines.
    known: (f64, f64),
    /// The clocks are taken as different.
    differs: bool,
    last: Option<f64>,
}

impl Drift {
    /// How much faster the clock here is, as far as that is known.
    pub(super) fn drift(&self) -> f64 {
        let (spread, rise) = self.said();
        (rise / spread).clamp(-MOST, MOST)
    }

    /// Spread and rise of all lines.
    fn said(&self) -> (f64, f64) {
        let of = |sum: (f64, f64), line: &Line| (sum.0 + line.spread, sum.1 + line.rise);
        let (spread, rise) = self.voices.iter().map(|followed| &followed.line).fold(self.known, of);
        (spread + DOUBT, rise)
    }

    fn follows(&self, time: f64) -> bool {
        self.last.is_some_and(|last| time - last < LAPSES)
    }

    /// The share a voice in its place is read faster by.
    fn rest(&self) -> f64 {
        if self.differs { -self.drift() } else { 0.0 }
    }

    /// A voice begins: how much faster it is to be read from its first frame on.
    pub(super) fn begin(&mut self, voice: VoiceId, stretched: bool, time: f64) -> f64 {
        let share = if self.follows(time) { self.rest() } else { 0.0 };
        self.follow(voice, stretched, share, time);
        share
    }

    fn follow(&mut self, voice: VoiceId, stretched: bool, share: f64, time: f64) -> usize {
        self.voices.push(Followed {
            voice,
            stretched,
            course: Course { from: share, to: share, since: time, sum: 0.0 },
            reports: VecDeque::new(),
            line: Line::default(),
            pulled: false,
            deaf_until: 0.0,
            shifts: 0,
        });
        self.voices.len() - 1
    }

    /// The other computer has told how it stands, whether or not that could be compared.
    pub(super) fn hears(&mut self, time: f64) {
        self.last = Some(time);
    }

    /// The voice was off by `off` at `time`, both playing on at the same speed.
    pub(super) fn note(&mut self, voice: VoiceId, stretched: bool, off: f64, time: f64) -> Wanted {
        self.hears(time);
        let known = self.voices.iter().position(|followed| followed.voice == voice);
        let i = known.unwrap_or_else(|| self.follow(voice, stretched, 0.0, time));
        let drift = self.drift();
        let followed = &mut self.voices[i];
        if time < followed.deaf_until {
            return Wanted::default();
        }
        if followed.stretched != stretched {
            followed.stretched = stretched;
            followed.reports.clear();
        }
        let own = off - followed.course.gained(time);
        let most = if stretched { REPORTS_STRETCHED } else { REPORTS };
        followed.reports.push_back((time, own));
        if followed.reports.len() > most {
            followed.reports.pop_front();
        }
        if followed.reports.len() < FEWEST {
            return Wanted::default();
        }
        let off = followed.off(time, drift);
        if followed.reports.len() == most {
            let at = middle(followed.reports.iter().map(|(at, _)| *at));
            let there = off - followed.course.gained(time) - drift * (time - at);
            let line = &followed.line;
            let expected = line.off + drift * (at - line.time);
            if line.weight > 1.0 && (there - expected).abs() > JUMP * if stretched { 2.0 } else { 1.0 } {
                let line = std::mem::take(&mut followed.line);
                self.learn(line);
            }
            self.voices[i].line.add(at, there);
        }
        let shift = self.wants_shift(i, time);
        let enough = self.voices[i].reports.len() >= FEWEST_FOR_SPEED;
        Wanted { share: if enough { self.share(i, off, time) } else { None }, shift }
    }

    /// How fast the voice is to be read, being off by `off`, if that is anything new.
    fn share(&mut self, i: usize, off: f64, time: f64) -> Option<f64> {
        let sure = SURE / self.said().0.sqrt();
        let least = if self.differs { SAME_CLOCK.1 } else { SAME_CLOCK.0.max(sure) };
        self.differs = self.drift().abs() > least;
        let (drift, rest) = (self.drift(), self.rest());
        let followed = &mut self.voices[i];
        let (far, near) = if followed.stretched { NEAR_STRETCHED } else { NEAR };
        followed.pulled = off.abs() > if followed.pulled { near } else { far };
        let share = if followed.pulled { (-drift - off / PULL).clamp(-MOST, MOST) } else { rest };
        let told = followed.course.to;
        if share == told || ((share - told).abs() < STEP && share != 0.0) {
            return None;
        }
        followed.course.turn(share, time);
        Some(share)
    }

    fn wants_shift(&mut self, i: usize, time: f64) -> Option<f64> {
        let followed = &mut self.voices[i];
        let gained = followed.course.gained(time);
        let last: Vec<f64> =
            followed.reports.iter().rev().take(FEWEST).map(|(_, off)| off + gained).collect();
        let off = middle(last.iter().copied());
        if off.abs() < HELPED {
            followed.shifts = 0;
        }
        let agree = last.iter().all(|one| (one - off).abs() < AGREE && one.abs() > FAR);
        (agree && followed.shifts < TRIES).then_some(-off)
    }

    /// What is known of the clocks from `line` stays known.
    fn learn(&mut self, line: Line) {
        let (spread, rise) = (self.known.0 + line.spread, self.known.1 + line.rise);
        let share = (KEPT / spread.max(1.0)).min(1.0);
        self.known = (spread * share, rise * share);
    }

    /// The voice was told to go where [`Wanted::shift`] says.
    pub(super) fn shifted(&mut self, voice: VoiceId, time: f64) {
        self.moved(voice);
        if let Some(followed) = self.voices.iter_mut().find(|followed| followed.voice == voice) {
            followed.shifts += 1;
            followed.deaf_until = time + SHIFTS;
        }
    }

    /// The voice is elsewhere, or was paused: how far it was off counts no more.
    pub(super) fn moved(&mut self, voice: VoiceId) {
        let Some(i) = self.voices.iter().position(|followed| followed.voice == voice) else { return };
        let line = self.voices[i].line;
        self.voices[i].begin_anew();
        self.learn(line);
    }

    /// Forgets voices that are gone.
    pub(super) fn tidy(&mut self, is_there: impl Fn(VoiceId) -> bool) {
        for i in (0..self.voices.len()).rev() {
            if !is_there(self.voices[i].voice) {
                let gone = self.voices.swap_remove(i);
                self.learn(gone.line);
            }
        }
    }

    /// The other computer has not been heard of for too long.
    pub(super) fn has_lapsed(&self, time: f64) -> bool {
        self.last.is_some() && !self.follows(time)
    }

    /// Follows nobody from now on; gives the voices that are not read at their own speed. What is known of the clocks stays
    /// known.
    pub(super) fn let_go(&mut self) -> Vec<VoiceId> {
        self.last = None;
        let voices = std::mem::take(&mut self.voices);
        voices.iter().for_each(|followed| self.learn(followed.line));
        voices
            .into_iter()
            .filter(|followed| followed.course.to != 0.0)
            .map(|followed| followed.voice)
            .collect()
    }

    #[cfg(test)]
    pub(super) fn told(&self, voice: VoiceId) -> f64 {
        self.voices.iter().find(|followed| followed.voice == voice).map_or(0.0, |followed| followed.course.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: VoiceId = VoiceId(1);

    /// A voice on this computer, how far it is off, and what is told of it.
    struct Sim {
        drift: Drift,
        time: f64,
        off: f64,
        share: f64,
        rng: fastrand::Rng,
        /// How fast the clocks really come apart, and how far reports may be wrong.
        real: f64,
        noise: f64,
        shifts: usize,
        /// Shifts do something.
        shiftable: bool,
        shares: Vec<f64>,
    }

    impl Sim {
        fn new(real: f64, noise: f64, off: f64) -> Self {
            let rng = fastrand::Rng::with_seed(3);
            let (drift, shares) = (Drift::default(), Vec::new());
            Self { drift, time: 0.0, off, share: 0.0, rng, real, noise, shifts: 0, shiftable: true, shares }
        }

        /// Gives the most it is off from `from` seconds on.
        fn run(&mut self, secs: f64, from: f64) -> f64 {
            let (end, from) = (self.time + secs, self.time + from);
            let (mut worst, mut speed) = (0.0_f64, self.share);
            while self.time < end {
                for _ in 0..25 {
                    speed += (self.share - speed).clamp(-MOST / 25.0, MOST / 25.0);
                    self.off += (self.real + speed) * 0.01;
                    self.time += 0.01;
                    if self.time > from {
                        worst = worst.max(self.off.abs());
                    }
                }
                let wrong = if self.rng.u8(..) < 10 { 0.03 } else { self.noise };
                let told = self.off + (self.rng.f64() - 0.5) * 2.0 * wrong;
                let wanted = self.drift.note(ONE, false, told, self.time);
                if let Some(shift) = wanted.shift {
                    self.shifts += 1;
                    self.off += if self.shiftable { shift } else { 0.0 };
                    self.drift.shifted(ONE, self.time);
                }
                if let Some(share) = wanted.share {
                    assert!(share.abs() <= MOST);
                    self.share = share;
                    self.shares.push(share);
                }
            }
            worst
        }
    }

    #[test]
    fn a_voice_comes_to_its_place_and_stays() {
        for ppm in [0.0, 20.0, -20.0, 100.0, -100.0, 500.0, -500.0] {
            for off in [0.0, 0.01, -0.03, 0.045] {
                let mut sim = Sim::new(ppm / 1e6, 0.001, off);
                let worst = sim.run(600.0, 90.0);
                assert!(worst < 0.0025, "{ppm} {off}: {worst}");
                assert_eq!(sim.shifts, 0);
                let known = sim.drift.drift() * 1e6;
                assert!((known - ppm).abs() < 10.0, "{ppm}: {known}");
            }
        }
    }

    /// Ten milliseconds in about seven seconds, and hardly past the place.
    #[test]
    fn it_does_not_go_past_its_place() {
        let mut sim = Sim::new(0.0, 0.0003, 0.02);
        sim.run(12.0, 0.0);
        assert!(sim.off < 0.01, "{}", sim.off);
        let mut least = f64::MAX;
        for _ in 0..200 {
            sim.run(0.25, 0.0);
            least = least.min(sim.off);
        }
        assert!(sim.off.abs() < 0.0015 && least > -0.001, "{} {least}", sim.off);
    }

    /// With the same clock nothing is done at all.
    #[test]
    fn what_is_right_is_left_alone() {
        let mut sim = Sim::new(0.0, 0.0008, 0.0005);
        sim.run(7200.0, 0.0);
        assert!(sim.shares.is_empty(), "{:?}", sim.shares);
        // Once it was brought to its place, it is read at its own speed.
        let mut sim = Sim::new(0.0, 0.0005, 0.02);
        sim.run(120.0, 0.0);
        assert_eq!(sim.share, 0.0);
    }

    #[test]
    fn far_off_is_shifted_but_not_for_ever() {
        let mut sim = Sim::new(50e-6, 0.001, -0.08);
        let worst = sim.run(120.0, 60.0);
        assert_eq!(sim.shifts, 1);
        assert!(worst < 0.0025, "{worst}");
        let mut sim = Sim::new(0.0, 0.001, 0.14);
        sim.shiftable = false;
        sim.run(20.0, 0.0);
        assert_eq!(sim.shifts, TRIES);
        // By the speed alone it comes there as well.
        sim.run(180.0, 0.0);
        assert!(sim.shifts == TRIES && sim.off.abs() < 0.002, "{} {}", sim.shifts, sim.off);
    }

    #[test]
    fn single_reports_shift_nothing() {
        let mut drift = Drift::default();
        for i in 0..100 {
            let off = if i % 3 == 2 { 0.1 } else { 0.0 };
            assert_eq!(drift.note(ONE, false, off, f64::from(i) * 0.25), Wanted::default());
        }
    }

    /// The sound of one of the two had a gap: that is made up for, and is not taken for a clock.
    #[test]
    fn a_gap_is_no_drift() {
        let mut sim = Sim::new(20e-6, 0.0005, 0.0);
        sim.run(120.0, 0.0);
        for _ in 0..5 {
            sim.off += 0.02;
            sim.run(30.0, 0.0);
            let known = sim.drift.drift();
            assert!((known - 20e-6).abs() < 40e-6, "{known}");
        }
        assert!(sim.run(60.0, 0.0) < 0.0025);
    }

    /// What is known of the clocks holds for the next voice, as long as somebody is followed.
    #[test]
    fn the_next_voice_begins_at_the_right_speed() {
        let mut sim = Sim::new(200e-6, 0.0005, 0.0);
        sim.run(120.0, 0.0);
        let mut drift = sim.drift;
        let two = VoiceId(2);
        assert!((drift.begin(two, false, sim.time) + 200e-6).abs() < 15e-6);
        drift.tidy(|voice| voice == two);
        assert!((drift.begin(VoiceId(3), false, sim.time) + 200e-6).abs() < 15e-6);
        assert!(!drift.has_lapsed(sim.time + 2.0) && drift.has_lapsed(sim.time + 4.0));
        assert_eq!(drift.let_go().len(), 2);
        assert_eq!(drift.begin(VoiceId(4), false, sim.time), 0.0);
        assert!(!drift.has_lapsed(sim.time + 100.0), "nobody is followed");
    }

    #[test]
    fn the_gain_of_a_course_is_what_it_sums_up_to() {
        let mut course = Course { from: 0.0, to: 0.0, since: 0.0, sum: 0.0 };
        course.turn(0.001, 1.0);
        course.turn(-0.001, 1.1);
        let mut sum = 0.0;
        for i in 0..20_000 {
            let time = f64::from(i) * 1e-4;
            let early = Course { from: 0.0, to: 0.001, since: 1.0, sum: 0.0 };
            sum += 1e-4 * if time < 1.1 { early.at(time) } else { course.at(time) };
        }
        assert!((course.gained(2.0) - sum).abs() < 1e-7, "{} {sum}", course.gained(2.0));
    }
}
