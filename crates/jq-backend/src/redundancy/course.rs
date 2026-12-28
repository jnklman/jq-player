//! Which of the two computers leads: only rules, without link or show.
//!
//! Each takeover has a number, higher than any before. Of two that both think they lead, the one with the higher number
//! does.

use std::time::{Duration, Instant};

use jq_core::RedundancyRole;

use super::message::Standing;
use super::state::Phase;

/// How long after the other one has taken over a control (a key, MIDI, OSC) does not take over in turn: it may have
/// been the same press, come in on both.
const SAME_PRESS: Duration = Duration::from_secs(2);

/// What comes of how the other one stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// This one leads: the other gets its show.
    Lead,
    /// The other one leads: its show is taken.
    Follow,
    /// The other one was started anew while this one still plays what it did before.
    Wait,
    /// The other one has taken over.
    StandDown,
    /// Nothing for now.
    Rest,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Course {
    pub role: RedundancyRole,
    pub phase: Phase,
    /// Of this computer's last takeover.
    pub term: u64,
    /// The highest heard of.
    pub seen_term: u64,
    /// The start of the program that is followed.
    run: Option<String>,
    stood_down: Option<Instant>,
}

impl Course {
    pub fn new(role: RedundancyRole, term: u64, seen_term: u64) -> Self {
        let phase = match role {
            RedundancyRole::Standalone => Phase::Alone,
            RedundancyRole::Primary => Phase::Leading,
            RedundancyRole::Backup => Phase::Preparing,
        };
        Self { role, phase, term, seen_term: seen_term.max(term), run: None, stood_down: None }
    }

    /// The other one (in this `run` of its program) has said how it stands; `quiet`: no cue runs here.
    pub fn met(&mut self, theirs: &Standing, run: &str, quiet: bool, now: Instant) -> Step {
        self.seen_term = self.seen_term.max(theirs.term);
        match (self.phase.leads(), theirs.leads) {
            (true, false) => {
                // Whoever takes over next has to come after both.
                self.term = self.seen_term;
                if theirs.follows { Step::Lead } else { Step::Rest }
            }
            (true, true) if self.wins(theirs) => Step::Rest,
            (true, true) => {
                self.stood_down = Some(now);
                self.run = Some(run.to_owned());
                self.phase = match self.role {
                    RedundancyRole::Backup => Phase::Preparing,
                    _ => Phase::StoodDown,
                };
                Step::StandDown
            }
            (false, true) => match self.phase {
                Phase::OnItsOwn if self.run.as_deref() != Some(run) && !quiet => Step::Wait,
                Phase::StoodDown => Step::Rest,
                _ => {
                    self.run = Some(run.to_owned());
                    Step::Follow
                }
            },
            (false, false) => Step::Rest,
        }
    }

    /// Of two that lead. (Equal numbers: both took over while they could not hear each other.)
    fn wins(&self, theirs: &Standing) -> bool {
        self.term > theirs.term || (self.term == theirs.term && self.role == RedundancyRole::Primary)
    }

    /// From now on the backup is told all that the other one does.
    pub fn begin(&mut self) {
        if self.phase.is_backup() {
            self.phase = Phase::Following;
        }
    }

    /// The other one has no show, or one that is not here yet.
    pub fn prepare(&mut self) {
        if self.phase.is_backup() {
            self.phase = Phase::Preparing;
        }
    }

    pub fn lost(&mut self) {
        if self.phase == Phase::Following {
            self.phase = Phase::OnItsOwn;
        }
    }

    /// The one that has stood down is the backup from now on. (A press that came in on both may still be on its way here.)
    pub fn join(&mut self) {
        (self.role, self.phase, self.run) = (RedundancyRole::Backup, Phase::Preparing, None);
    }

    /// Whether a control may take over now; the user's own click always may.
    pub fn control_may_take_over(&self, now: Instant) -> bool {
        self.stood_down.is_none_or(|at| now.saturating_duration_since(at) > SAME_PRESS)
    }

    /// This one leads from now on.
    pub fn take_over(&mut self) {
        self.term = self.seen_term.max(self.term).saturating_add(1);
        self.seen_term = self.term;
        self.phase = Phase::Leading;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RedundancyRole::{Backup, Primary};

    fn standing(course: &Course) -> Standing {
        Standing {
            role: course.role,
            leads: course.phase.leads(),
            follows: course.phase.is_backup(),
            term: course.term,
            port: 1,
        }
    }

    /// Lets each hear how the other stands.
    fn meet(primary: &mut Course, backup: &mut Course, run: &str) -> (Step, Step) {
        let now = Instant::now();
        let (one, other) = (standing(primary), standing(backup));
        (primary.met(&other, "backup", true, now), backup.met(&one, run, true, now))
    }

    fn pair() -> (Course, Course) {
        let (mut primary, mut backup) = (Course::new(Primary, 0, 0), Course::new(Backup, 0, 0));
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::Lead, Step::Follow));
        backup.begin();
        assert_eq!(backup.phase, Phase::Following);
        (primary, backup)
    }

    #[test]
    fn a_takeover_with_the_link_has_the_primary_stand_down() {
        let (mut primary, mut backup) = pair();
        backup.take_over();
        assert_eq!(meet(&mut primary, &mut backup, "one").0, Step::StandDown);
        assert_eq!((primary.phase, backup.phase), (Phase::StoodDown, Phase::Leading));
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::Rest, Step::Rest));
        // And back: the backup follows again.
        primary.take_over();
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::Rest, Step::StandDown));
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::Lead, Step::Follow));
    }

    #[test]
    fn a_takeover_without_the_link_counts_once_it_is_back() {
        let (mut primary, mut backup) = pair();
        backup.lost();
        assert_eq!(backup.phase, Phase::OnItsOwn);
        backup.take_over();
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::StandDown, Step::Rest));
        // The primary was restarted meanwhile and knows nothing of it.
        let mut restarted = Course::new(Primary, 0, 0);
        assert_eq!(meet(&mut restarted, &mut backup, "two").0, Step::StandDown);
        // Also if it had heard of it before.
        let mut restarted = Course::new(Primary, primary.term, primary.seen_term);
        assert_eq!(meet(&mut restarted, &mut backup, "three").0, Step::StandDown);
    }

    #[test]
    fn a_backup_that_led_yesterday_follows_today() {
        let (mut primary, mut backup) = (Course::new(Primary, 0, 0), Course::new(Backup, 4, 4));
        assert_eq!(meet(&mut primary, &mut backup, "one"), (Step::Lead, Step::Follow));
        assert_eq!(primary.term, 4);
        backup.take_over();
        assert_eq!(meet(&mut primary, &mut backup, "one").0, Step::StandDown);
    }

    #[test]
    fn a_primary_started_anew_is_followed_only_when_nothing_runs() {
        let (primary, mut backup) = pair();
        backup.lost();
        let now = Instant::now();
        let theirs = standing(&primary);
        assert_eq!(backup.clone().met(&theirs, "one", false, now), Step::Follow, "the same run");
        assert_eq!(backup.met(&theirs, "two", false, now), Step::Wait);
        assert_eq!(backup.met(&theirs, "two", true, now), Step::Follow);
    }

    #[test]
    fn one_press_that_comes_in_on_both_takes_over_once() {
        let (mut primary, mut backup) = pair();
        backup.take_over();
        let now = Instant::now();
        primary.met(&standing(&backup), "backup", true, now);
        primary.join();
        assert_eq!((primary.role, primary.phase), (Backup, Phase::Preparing));
        assert!(!primary.control_may_take_over(now + Duration::from_millis(20)));
        assert!(primary.control_may_take_over(now + SAME_PRESS * 2));
    }

    #[test]
    fn no_number_of_a_takeover_overflows() {
        let mut course = Course::new(Backup, 3, u64::MAX);
        course.take_over();
        assert_eq!((course.term, course.phase), (u64::MAX, Phase::Leading));
    }
}
