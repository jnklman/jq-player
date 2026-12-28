//! That the backup stays what the primary is: the primary tells all that runs as the backup begins to follow and some
//! times a second from then on, and the backup becomes that, or sets right what has come apart.

use std::time::{Duration, Instant, SystemTime};

use jq_core::{Commanded, Compared, Missed, RunnerSnapshot, Told};
use jq_link::Stamp;
use serde::{Deserialize, Serialize};

use super::lead::Follower;
use super::message::Message;
use super::packer::Mark;
use super::state::{LastCommand, LastGo, NotReady, Phase, Together};
use super::{Redundancy, Stage};
use crate::session::Session;

/// How often the primary tells what runs.
const REPORT_EVERY: Duration = Duration::from_millis(250);
/// How often the shown distance of the two changes at most: it is never quite the same.
const SHOWN_EVERY: Duration = Duration::from_secs(1);
/// If for so long no report could be compared, the two have lost each other, and the backup begins to follow anew.
const LOST_TRACK: Duration = Duration::from_secs(3);
/// So often it does at most.
const ANEW_EVERY: Duration = Duration::from_secs(2);

/// All that ran on the primary at a moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The version of the show it goes by.
    pub version: String,
    /// When that was, by the primary's clock.
    pub at: Stamp,
    pub runs: RunnerSnapshot,
}

/// What the backup knows of how well it follows.
#[derive(Default)]
pub struct Following {
    /// Since when no report could be compared.
    astray: Option<Instant>,
    /// When it last asked to begin anew, and for a report out of turn.
    anew: Option<Instant>,
    asked: Option<Instant>,
    /// The furthest two cues were apart (in ms) since that was last shown, and when that was.
    furthest: Option<u32>,
    shown: Option<Instant>,
    together: Together,
}

impl Redundancy {
    // As the one that leads:

    /// Has the backup begin to follow, anew if it does already: it gets the show as it is now, unless it has that, and all
    /// that runs. From there on it is told what is done.
    pub(super) fn begin(&mut self, follower: &mut Follower, session: &mut Session, at: Mark, now: Instant) {
        if follower.given != Some(at) {
            let Some((packed, sent)) = self.tracked.as_ref().and_then(|tracked| tracked.packed(at)) else {
                return;
            };
            follower.given = Some(*packed);
            self.send(Message::Show(Box::new(sent.clone())));
            if *packed != at {
                return;
            }
        }
        follower.begin().into_iter().for_each(|settings| self.send(settings));
        session.runner.set_telling(None);
        session.runner.set_telling(Some(now));
        if let Some(report) = self.report(session, now) {
            self.send(Message::Begin(Box::new(report)));
        }
        follower.reported = Some(now);
    }

    /// Tells what runs, if that is due and the backup has all that was done until now.
    pub(super) fn tell_report(&mut self, follower: &mut Follower, session: &Session, at: Mark, now: Instant) {
        let due = follower.reported.is_none_or(|last| now.saturating_duration_since(last) >= REPORT_EVERY);
        if !(due || follower.wants_report) || !follower.has_all(at) {
            return;
        }
        if let (Some(report), Some(link)) = (self.report(session, now), &self.link) {
            link.report(Message::Report(Box::new(report)));
        }
        (follower.reported, follower.wants_report) = (Some(now), false);
    }

    /// The backup has the show as it is.
    fn report(&self, session: &Session, now: Instant) -> Option<Report> {
        let (_, sent) = self.tracked.as_ref()?.packed(super::mark(session))?;
        let at = self.link.as_ref()?.stamp(now);
        Some(Report { version: sent.version.hash.clone(), at, runs: session.runner.snapshot(now) })
    }

    // As the backup:

    /// How long ago `report` was made; soon after connecting that is not known yet.
    fn age(&self, report: &Report, now: Instant) -> Duration {
        let at = self.link.as_ref().and_then(|link| link.instant(report.at));
        at.map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    /// Whether the show here is the one `report` goes by.
    fn goes_by_our_show(&self, report: &Report, session: &Session) -> bool {
        let known = self.file.of(&session.show().id.to_string());
        known.and_then(|known| known.history.present()).is_some_and(|present| present.hash == report.version)
    }

    /// From here on this computer does what the primary does, beginning with all that runs there.
    pub(super) fn take_begin(&mut self, report: &Report, stage: &mut Stage<'_>, now: Instant) {
        let Some(session) = stage.session.as_mut() else { return };
        if !self.goes_by_our_show(report, session) {
            (self.holdup, self.wanted) = (Some(NotReady::Show), true);
            self.send(Message::Want);
            return;
        }
        let begins = self.course.phase != Phase::Following;
        self.course.begin();
        (self.holdup, self.yields) = (None, false);
        let anew = self.following.anew;
        let repairs = self.following.together.repairs;
        self.following = Following { anew, ..Following::default() };
        self.begin_watching(Some(&*session));
        let compared = session.take_over_state(&report.runs, self.age(report, now), now);
        // (What it takes to begin is nothing that had come apart.)
        self.following.together.repairs = if begins { 0 } else { repairs + compared.repairs.len() as u32 };
        self.following.together.lacks.clone_from(&compared.lacks);
        self.note_compared(compared, now);
    }

    pub(super) fn take_report(&mut self, report: &Report, stage: &mut Stage<'_>, now: Instant) {
        if self.course.phase != Phase::Following {
            return;
        }
        let Some(session) = stage.session.as_mut() else { return };
        let mut compared = Compared::default();
        if self.goes_by_our_show(report, session) {
            compared = session.runner.compare(&report.runs, self.age(report, now), now);
        }
        if !compared.judged {
            // (A show may wait for its files.)
            let since = *self.following.astray.get_or_insert(now);
            if self.is_holding_show() {
                self.following.astray = None;
            } else if now.saturating_duration_since(since) >= LOST_TRACK {
                self.begin_anew(now);
            }
            return;
        }
        self.following.astray = None;
        let furthest = compared.offsets.iter().filter(|offset| !offset.paused);
        let furthest = furthest.map(|offset| (offset.secs.abs() * 1000.0).round() as u32).max();
        let following = &mut self.following;
        following.furthest = following.furthest.max(furthest);
        if following.shown.is_none_or(|last| now.saturating_duration_since(last) >= SHOWN_EVERY) {
            following.shown = Some(now);
            following.together.apart_ms = following.furthest.take();
        }
        following.together.repairs += compared.repairs.len() as u32;
        if following.together.lacks != compared.lacks {
            following.together.lacks.clone_from(&compared.lacks);
        }
        self.note_compared(compared, now);
    }

    fn note_compared(&self, compared: Compared, now: Instant) {
        #[cfg(test)]
        self.services.pretence.lock().unwrap().compared.push((now, compared));
        #[cfg(not(test))]
        let _ = (compared, now);
    }

    /// Asks the primary for the show, if it is another one, and for all that runs.
    fn begin_anew(&mut self, now: Instant) {
        let lately = |last: Instant| now.saturating_duration_since(last) < ANEW_EVERY;
        if self.following.anew.is_some_and(lately) {
            return;
        }
        (self.following.anew, self.following.astray) = (Some(now), None);
        self.send(Message::Follows);
    }

    /// Does what was done on the primary.
    pub(super) fn take_told(&mut self, told: &Told, stage: &mut Stage<'_>, now: Instant) {
        let Some(session) = stage.session.as_mut().filter(|_| self.course.phase == Phase::Following) else {
            return;
        };
        // It is in what this computer has begun with.
        if told.number <= session.runner.told_number() {
            return;
        }
        if matches!(told.commanded(), Some(Commanded::Go(_) | Commanded::Start(_))) {
            self.step = Some(now);
        }
        match session.obey(told, now) {
            Ok(()) => {}
            Err(Missed::Gone) => self.begin_anew(now),
            // The next two reports say what is right; the first of them need not take its time.
            Err(Missed::NotRunning) => {
                let lately = |last: Instant| now.saturating_duration_since(last) < REPORT_EVERY;
                if !self.following.asked.is_some_and(lately) {
                    self.following.asked = Some(now);
                    self.send(Message::Compare);
                }
            }
        }
        let at = SystemTime::now();
        if let Some(cue) = told.go_cue() {
            self.last_go = Some(LastGo { cue, at });
        }
        if let Some(what) = told.commanded() {
            self.last_command = Some(LastCommand { what, at });
        }
    }

    /// How close the two are, while this one follows.
    pub(super) fn together(&self) -> Option<Together> {
        (self.course.phase == Phase::Following).then(|| self.following.together.clone())
    }
}
