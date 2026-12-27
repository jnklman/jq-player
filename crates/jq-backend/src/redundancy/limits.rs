//! What both computers have room for: how many reverbs and stretchers cues get at once is measured on each, so both go by
//! the smaller number. It holds until the pair is given up, also without a connection: a loose cable must not change how
//! the show sounds.

use jq_core::most_reverbs;
use serde::{Deserialize, Serialize};

use super::message::Message;
use super::state::{Limit, Limits};
use super::{Redundancy, RedundancyRole};
use crate::session::Session;

/// What a computer has room for.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Able {
    /// Share of real time one reverb takes; 0: it does not matter.
    pub reverb_cost: f64,
    pub stretchers: usize,
}

impl Able {
    fn of(session: &Session) -> Self {
        let runner = &session.runner;
        Self { reverb_cost: runner.own_reverb_cost(), stretchers: runner.own_stretchers() }.sane()
    }

    /// As it came from outside.
    pub fn sane(self) -> Self {
        let costs = self.reverb_cost.is_finite() && self.reverb_cost > 0.0;
        Self { reverb_cost: if costs { self.reverb_cost } else { 0.0 }, ..self }
    }

    /// What two have room for.
    fn both(self, other: Self) -> Self {
        Self {
            reverb_cost: self.reverb_cost.max(other.reverb_cost),
            stretchers: self.stretchers.min(other.stretchers),
        }
    }
}

impl Redundancy {
    fn able(&self, session: &Session) -> Able {
        #[cfg(test)]
        if let Some(able) = self.services.pretence.lock().unwrap().able {
            return able;
        }
        Able::of(session)
    }

    /// What the other one has room for, while there is a pair.
    fn theirs_able(&self) -> Option<Able> {
        self.file.known.other_able.filter(|_| self.settings.role != RedundancyRole::Standalone)
    }

    /// Has the open show go by what both have room for, and tells the other one what this one has.
    pub(super) fn agree(&mut self, session: &mut Session) {
        let own = self.able(session);
        let both = self.theirs_able().map(|theirs| own.both(theirs));
        session.runner.set_reverb_cost(both.map(|both| both.reverb_cost));
        session.runner.set_stretchers(both.map(|both| both.stretchers));
        if self.peer.is_some() && self.told_able != Some(own) {
            self.told_able = Some(own);
            self.send(Message::Able(own));
        }
    }

    pub(super) fn take_able(&mut self, theirs: Option<Able>) {
        let theirs = theirs.map(Able::sane);
        if self.file.known.other_able != theirs {
            self.file.known.other_able = theirs;
            self.file.save();
        }
    }

    pub(super) fn limits(&self, session: Option<&Session>) -> Option<Limits> {
        let (own, theirs) = (self.able(session?), self.theirs_able()?);
        Some(Limits {
            reverbs: Limit { own: most_reverbs(own.reverb_cost), other: most_reverbs(theirs.reverb_cost) },
            stretchers: Limit { own: Some(own.stretchers), other: Some(theirs.stretchers) },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smaller_number_counts_and_nonsense_does_not() {
        let able = |reverb_cost, stretchers| Able { reverb_cost, stretchers };
        assert_eq!(able(0.01, 8).both(able(0.02, 12)), able(0.02, 8));
        assert_eq!(able(0.01, 8).both(able(0.0, 3)), able(0.01, 3));
        for cost in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(able(cost, 3).sane(), able(0.0, 3));
        }
        let limit = |own, other| Limit { own, other };
        assert_eq!(
            (limit(Some(9), Some(6)).agreed(), limit(Some(9), Some(6)).is_by_other()),
            (Some(6), true)
        );
        assert_eq!((limit(Some(6), None).agreed(), limit(Some(6), None).is_by_other()), (Some(6), false));
        assert_eq!((limit(None, Some(6)).agreed(), limit(None, Some(6)).is_by_other()), (Some(6), true));
        assert_eq!((limit(None, None).agreed(), limit(Some(6), Some(6)).is_by_other()), (None, false));
    }
}
