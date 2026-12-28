//! How the two computers are doing: what each tells of itself with every heartbeat, which goes out also while its show
//! thread stands still, and what the backup makes of it ([`super::alarm`]).

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime};

use jq_audio::Waits;
use jq_link::Lost;
use serde::{Deserialize, Serialize};

#[cfg(test)]
use super::alarm::Tone;
use super::alarm::{Alarm, Decision, Failure, Line, Senses, Sound, hangs};
use super::state::{Health, TakenBy, Trouble};
use super::{Redundancy, Stage, UNHEARD};
use crate::session::{OutputNow, Session};

/// How long a device may ask for no sound before that is told. (The largest buffer lasts under 200 ms.)
const STANDS: Duration = Duration::from_secs(1);

/// What a computer tells of itself with each heartbeat, beside how long its show thread has not moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beat {
    pub sound: Sound,
    /// Its show thread waits for something that may take its time: a driver, or a show being opened.
    pub waits: bool,
    /// Its pilot tone goes out, for so long that it can be heard.
    pub sends: bool,
}

/// Where the link's threads read it.
#[derive(Default)]
pub struct Pulse {
    sound: AtomicU8,
    pub waits: Waits,
    sends: AtomicBool,
}

impl Pulse {
    const SOUNDS: [Sound; 5] = [Sound::Closed, Sound::Absent, Sound::Plays, Sound::Lost, Sound::Stands];

    pub fn beat(&self) -> Beat {
        let sound = Self::SOUNDS.get(usize::from(self.sound.load(Ordering::Relaxed)));
        Beat {
            sound: sound.copied().unwrap_or_default(),
            waits: self.waits.is_waiting(),
            sends: self.sends.load(Ordering::Relaxed),
        }
    }

    pub fn set_sends(&self, sends: bool) {
        self.sends.store(sends, Ordering::Relaxed);
    }

    fn set_sound(&self, sound: Sound) {
        let of = Self::SOUNDS.iter().position(|is| *is == sound).unwrap_or(0);
        self.sound.store(of as u8, Ordering::Relaxed);
    }
}

/// Follows this computer's audio output, across the shows. A device that has never played is not lost, whether it is
/// wanted that way or not there yet, and neither is one whose place another has taken in the settings.
#[derive(Default)]
struct SoundWatch {
    /// The device that has played, as the settings have it.
    played: Option<Device>,
    callbacks: u32,
    moved: Option<Instant>,
}

/// Host and device, as the settings have them.
pub type Device = (Option<String>, Option<String>);

impl SoundWatch {
    fn look(&mut self, output: Option<(Device, OutputNow)>, now: Instant) -> Sound {
        let Some((device, output)) = output else { return Sound::Closed };
        if let OutputNow::Open { callbacks } = output
            && callbacks != self.callbacks
        {
            (self.callbacks, self.moved) = (callbacks, Some(now));
            // (0: opened anew, and still to start.)
            if callbacks > 0 {
                self.played = Some(device);
                return Sound::Plays;
            }
        }
        let has_played = self.played.as_ref().is_some_and(|played| *played == device);
        match output {
            _ if !has_played => Sound::Absent,
            OutputNow::Gone => Sound::Lost,
            // (One that never starts is given up by who opened it.)
            OutputNow::Open { callbacks: 0 } => Sound::Plays,
            OutputNow::Open { .. } => {
                let stands = self.moved.is_some_and(|at| now.saturating_duration_since(at) >= STANDS);
                if stands { Sound::Stands } else { Sound::Plays }
            }
        }
    }
}

/// What the redundancy keeps about how the two are doing.
#[derive(Default)]
pub struct Watching {
    output: SoundWatch,
    sound: Sound,
    alarm: Alarm,
    /// This computer has done what the primary does, since it became the backup.
    pub followed: bool,
    /// The one that leads now has taken the lead from this one, or from who led before.
    pub accepts: bool,
    /// How the connection was lost, until there is one again.
    pub lost: Option<Lost>,
    /// The failure as shown: when it began by the clock on the wall.
    shown: Option<(Failure, Instant, SystemTime)>,
}

/// What tests make up of the outside world.
#[cfg(test)]
#[derive(Default)]
pub struct Pretended {
    /// In place of what this computer's output does.
    pub sound: Option<Sound>,
    /// In place of what this computer's input hears.
    pub tone: Option<Tone>,
    /// What each report came to.
    pub compared: Vec<(Instant, jq_core::Compared)>,
    /// What this computer has room for, in place of what was measured.
    pub able: Option<super::limits::Able>,
    /// Who answers a search on the network.
    pub found: Vec<super::Found>,
    /// Those of the show thread, to have it wait.
    pub waits: Option<Waits>,
}

#[cfg(test)]
pub type Pretence = std::sync::Arc<std::sync::Mutex<Pretended>>;

impl Watching {
    /// How this computer's own output does.
    pub fn sound(&self) -> Sound {
        self.sound
    }
}

impl Redundancy {
    /// Looks how this computer's output does, for the heartbeats.
    pub(super) fn look_at_output(&mut self, session: Option<&Session>, now: Instant) {
        let sound = self.watching.output.look(session.map(Session::output_now), now);
        #[cfg(test)]
        let sound = self.services.pretence.lock().unwrap().sound.unwrap_or(sound);
        self.watching.sound = sound;
        self.pulse.set_sound(sound);
    }

    /// Notes when the show thread of the other computer last moved, by its heartbeats.
    pub(super) fn listen(&mut self) {
        let alive = self.link.as_ref().and_then(|link| link.peer_beat());
        if let Some(beat) = &alive {
            // (While it waits for a driver its output may be gone already.)
            self.tones.they_send = beat.value.sends && !beat.value.waits;
        }
        if let Some(at) = alive.and_then(|beat| beat.at.checked_sub(beat.idle)) {
            self.heard = self.heard.max(Some(at));
        }
    }

    /// Nothing the other computer did in the last moment is known: it may not have sent what it should have.
    pub(super) fn is_unheard(&self, now: Instant) -> bool {
        let silent = |heard: Instant| now.saturating_duration_since(heard) > UNHEARD;
        self.peer.is_none() || self.heard.is_some_and(silent)
    }

    fn senses(&self, session: Option<&Session>) -> Senses {
        let beat = self.link.as_ref().and_then(|link| link.peer_beat());
        let line = match self.watching.lost {
            _ if self.peer.is_some() => Line::There,
            Some(Lost::Left | Lost::Replaced) | None => Line::Left,
            Some(Lost::Silent) => Line::Silent,
            Some(Lost::Closed | Lost::TooSlow | Lost::Broken | Lost::Overrun) => Line::Closed,
        };
        Senses {
            line,
            idle: beat.as_ref().map_or(Duration::ZERO, |beat| beat.idle),
            waits: beat.as_ref().is_some_and(|beat| beat.value.waits),
            sound: beat.map_or(Sound::default(), |beat| beat.value.sound),
            tone: self.tone(session),
            own_sound: self.watching.sound == Sound::Plays,
        }
    }

    /// This backup follows from now on. If it was led before by this one, its user knows how it is doing.
    pub(super) fn begin_watching(&mut self, session: Option<&Session>) {
        self.watching.followed = true;
        if std::mem::take(&mut self.watching.accepts) {
            let senses = self.senses(session);
            self.watching.alarm.accept(&senses);
        }
    }

    /// As the backup: whether the primary has failed, and takes over if that is what the user wants.
    pub(super) fn watch(&mut self, stage: &mut Stage<'_>, now: Instant) {
        // (A primary started anew is another matter.)
        let watches = self.course.phase.is_backup()
            && self.watching.followed
            && !self.waiting
            && stage.session.is_some();
        if !watches {
            self.watching.alarm.clear();
            return;
        }
        let senses = self.senses(stage.session.as_ref());
        let failure = self.watching.alarm.look(&senses, now);
        if let Some((failure, _)) = failure
            && self.watching.alarm.decide(self.settings.takeover, &senses) == Some(Decision::TakesOver)
        {
            // (There is a show, so nothing speaks against it.)
            let _ = self.take_over(TakenBy::Itself(failure), stage);
        }
    }

    pub(super) fn keep_waiting(&mut self) {
        self.watching.alarm.keep_waiting();
    }

    /// The primary's failure, for a frontend.
    pub(super) fn trouble(&mut self, session: Option<&Session>, now: Instant) -> Option<Trouble> {
        if !self.course.phase.is_backup() {
            self.watching.shown = None;
            return None;
        }
        let senses = self.senses(session);
        let (failure, since) = self.watching.alarm.failure()?;
        let asks = self.watching.alarm.decide(self.settings.takeover, &senses) == Some(Decision::Asks);
        // (Told once, or it would be another moment each time.)
        let at = match self.watching.shown {
            Some((shown, began, at)) if (shown, began) == (failure, since) => at,
            _ => SystemTime::now() - now.saturating_duration_since(since),
        };
        self.watching.shown = Some((failure, since, at));
        Some(Trouble { failure, since: at, asks })
    }

    /// What the other computer says of itself, for a frontend.
    pub(super) fn health(&self) -> Option<Health> {
        let beat = self.link.as_ref().filter(|_| self.peer.is_some())?.peer_beat()?;
        let waits = beat.value.waits;
        Some(Health {
            sound: beat.value.sound,
            hangs: hangs(beat.idle, waits),
            waits: waits && beat.idle >= STANDS,
        })
    }

    /// Alone again, or with another part: nothing of before counts.
    pub(super) fn forget_watching(&mut self) {
        let output = std::mem::take(&mut self.watching.output);
        self.watching = Watching { output, sound: self.watching.sound, ..Watching::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_output_that_has_played_can_be_lost() {
        let device = |name: &str| (None, Some(name.to_owned()));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let open = |callbacks| OutputNow::Open { callbacks };
        let mut watch = SoundWatch::default();
        let mut look = |name: &str, output, ms| watch.look(Some((device(name), output)), at(ms));
        assert_eq!(look("desk", OutputNow::Gone, 0), Sound::Absent);
        assert_eq!(look("desk", open(0), 100), Sound::Absent, "still to start");
        assert_eq!(look("desk", open(5), 200), Sound::Plays);
        assert_eq!(look("desk", open(5), 1100), Sound::Plays);
        assert_eq!(look("desk", open(5), 1200), Sound::Stands);
        assert_eq!(look("desk", open(6), 1300), Sound::Plays);
        assert_eq!(look("desk", OutputNow::Gone, 1400), Sound::Lost);
        // Tried again it may take a while to start.
        assert_eq!(look("desk", open(0), 9000), Sound::Plays);
        assert_eq!(look("desk", OutputNow::Gone, 9100), Sound::Lost);
        // The user has chosen another one, which is not there either.
        assert_eq!(look("other", OutputNow::Gone, 9200), Sound::Absent);
        assert_eq!(watch.look(None, at(9300)), Sound::Closed);
        // The same device with the next show.
        assert_eq!(watch.look(Some((device("desk"), OutputNow::Gone)), at(9400)), Sound::Lost);
    }

    #[test]
    fn a_beat_is_what_was_told_last() {
        let pulse = Pulse::default();
        assert_eq!(pulse.beat(), Beat::default());
        for sound in Pulse::SOUNDS {
            pulse.set_sound(sound);
            assert_eq!(pulse.beat().sound, sound);
        }
        let _waiting = pulse.waits.begin();
        assert!(pulse.beat().waits);
    }
}
