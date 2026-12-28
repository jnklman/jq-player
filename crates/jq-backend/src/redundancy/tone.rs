//! The pilot tones: when this computer sends its own, and what it makes of the other one's.
//!
//! A tone says that what comes out of an output is worth hearing: a changeover unit that finds none goes over to the other
//! computer. So whoever leads sends one, and so does the backup once it does what the primary does, by which the primary
//! knows as well that the backup's sound comes out. One that was taken over from sends none, which switches the sound with
//! the takeover, and neither does a backup that has yet to get there. A primary started anew waits a moment before it begins: the
//! backup may play on what it knows nothing of.
//!
//! With each heartbeat a computer says whether it sends. A tone that is missing while it does not (another device is being
//! opened, no show is open) says nothing, also if the connection is lost right then.

use std::time::{Duration, Instant};

use jq_audio::{BACKUP_TONE, PRIMARY_TONE, Sense, ToneOut};
use jq_core::{InputStatus, RedundancyRole};

use super::alarm::{Sound, Tone};
use super::state::{Hears, Listens, NotReady, Phase, Pilot, Sends, Silence};
use super::{Redundancy, is_quiet};
use crate::session::{Session, ToneIn};

/// How long a primary started anew waits to meet the backup before it sends its tone.
const MEETING: Duration = Duration::from_secs(10);
/// How long a show thread that hung has to go on well before the tone is back.
const SETTLES: Duration = Duration::from_secs(1);
/// So long after its begin the other computer has surely heard the tone, if it can.
const KNOWN: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct Tones {
    /// It was sent already, or its user has said what this computer is: no more waiting for the other one.
    begun: bool,
    possible: Option<Instant>,
    /// Silent until then, after this show thread hung.
    settles: Option<Instant>,
    sends: Option<Sends>,
    /// It goes out, since then.
    since: Option<Instant>,
    /// The other computer sends its own, as it said last.
    pub they_send: bool,
    /// The level shown: it follows only what is more than rounding.
    level: Option<i32>,
}

impl Tones {
    /// Of a computer whose part its user has just chosen.
    pub fn at_once() -> Self {
        Self { begun: true, ..Self::default() }
    }

    fn shown_level(&mut self, db: Option<f64>) -> Option<i32> {
        self.level = db.map(|db| match self.level {
            Some(shown) if (db - f64::from(shown)).abs() < 0.8 => shown,
            _ => db.round() as i32,
        });
        self.level
    }
}

/// The frequencies of the other computer's tone and of the own one, for one with this role; `swapped`: the two have changed
/// places ([`super::RedundancyState::tones_swapped`]).
pub fn tones_of(role: RedundancyRole, swapped: bool) -> (f64, f64) {
    match (role == RedundancyRole::Backup) != swapped {
        true => (PRIMARY_TONE, BACKUP_TONE),
        false => (BACKUP_TONE, PRIMARY_TONE),
    }
}

fn hears(tone: &ToneIn, they_send: bool) -> Hears {
    if !matches!(tone.input.status, InputStatus::Running | InputStatus::Silent) {
        return Hears::Nothing;
    }
    match (tone.heard.other, tone.heard.own) {
        (Sense::Heard, Sense::Heard) => Hears::Both,
        (Sense::Heard, _) => Hears::Other,
        (_, Sense::Heard) => Hears::Itself,
        (Sense::Gone, _) if tone.unsure => Hears::Unsure,
        (Sense::Gone, _) if !they_send => Hears::Stopped,
        (Sense::Gone, _) => Hears::Gone,
        (Sense::Never, _) => Hears::Nothing,
    }
}

impl Redundancy {
    fn has_tones(&self) -> bool {
        self.settings.tone.on && self.settings.role != RedundancyRole::Standalone
    }

    /// Has the output send this computer's tone, or not, and tells it that the show thread moves; has the other one's
    /// listened for. For every pass, after what the other computer has told: it may have taken over meanwhile.
    pub(super) fn look_after_tone(&mut self, session: Option<&mut Session>, now: Instant) {
        let sends = self.has_tones().then(|| match self.why_silent(session.as_deref(), now) {
            None => Sends::On,
            Some(why) => Sends::Off(why),
        });
        self.tones.begun |= matches!(sends, Some(Sends::On | Sends::Off(Silence::StoodDown)));
        self.touched |= self.tones.sends != sends;
        self.tones.sends = sends;
        let mut goes_out = false;
        if let Some(session) = session {
            let (other, own) = tones_of(self.settings.role, self.file.known.tones_swapped);
            let level = (sends == Some(Sends::On)).then_some(self.settings.tone.level_db);
            let channel = self.settings.tone.channel.filter(|_| self.has_tones());
            session.play_tone(channel.map(|channel| ToneOut {
                channel,
                frequency: own as f32,
                level_db: level,
            }));
            session.listen_for_tone((other, own));
            goes_out = session.output.plays_tone() && self.watching.output_plays();
        }
        self.tones.since = if goes_out { self.tones.since.or(Some(now)) } else { None };
        let known = self.tones.since.is_some_and(|since| now.saturating_duration_since(since) >= KNOWN);
        self.pulse.set_sends(known);
    }

    /// Why this computer sends no tone now.
    fn why_silent(&mut self, session: Option<&Session>, now: Instant) -> Option<Silence> {
        let Some(channel) = self.settings.tone.channel else { return Some(Silence::NoChannelSet) };
        let Some(session) = session else { return Some(Silence::NoShow) };
        match self.course.phase {
            Phase::StoodDown => return Some(Silence::StoodDown),
            Phase::Preparing => return Some(Silence::Preparing),
            Phase::Alone | Phase::Leading | Phase::Following | Phase::OnItsOwn => {}
        }
        if !session.has_audio() {
            return Some(Silence::NoDevice);
        }
        if let Some(channels) = session.output.stream_channels().filter(|&channels| channel > channels) {
            return Some(Silence::NoChannel { channels });
        }
        if !self.tones.begun
            && let Some(why) = self.waits_for_backup(session, now)
        {
            return Some(why);
        }
        // The callback has stopped it. Once this thread has moved for a while it goes on, unless the other one leads by now.
        if session.output.tone_hangs() {
            self.tones.settles = Some(now + SETTLES);
        }
        self.tones.settles = self.tones.settles.filter(|until| now < *until);
        self.tones.settles.map(|_| Silence::Hung)
    }

    /// Whether a primary started anew has yet to find out if the backup plays on without it.
    fn waits_for_backup(&mut self, session: &Session, now: Instant) -> Option<Silence> {
        if self.settings.role != RedundancyRole::Primary
            || self.file.known.key.is_none()
            || self.taken.is_some()
        {
            return None;
        }
        match self.follower.as_ref().and_then(|follower| follower.lacks.as_ref()) {
            // (What is played here is meant to be heard.)
            Some(lacks) => {
                let plays_on = lacks.contains(&NotReady::PlaysOn) && is_quiet(Some(session));
                plays_on.then_some(Silence::BackupPlaysOn)
            }
            None => {
                let since = *self.tones.possible.get_or_insert(now);
                (now.saturating_duration_since(since) < MEETING).then_some(Silence::Meeting)
            }
        }
    }

    /// Whether the other computer's pilot tone is heard here.
    pub(super) fn tone(&self, session: Option<&Session>) -> Tone {
        #[cfg(test)]
        if let Some(tone) = self.services.pretence.lock().unwrap().tone {
            return tone;
        }
        let tone = session.and_then(Session::tone_in).map(|tone| hears(tone, self.tones.they_send));
        match tone {
            Some(Hears::Other | Hears::Both) => Tone::Heard,
            Some(Hears::Gone) => Tone::Gone,
            _ => Tone::Unknown,
        }
    }

    /// Both tones, for a frontend.
    pub(super) fn pilot(&mut self, session: Option<&Session>) -> Option<Pilot> {
        let sends = self.tones.sends?;
        let listens = session.and_then(Session::tone_in).map(|tone| Listens {
            input: tone.input.clone(),
            hears: hears(tone, self.tones.they_send),
            level_db: self.tones.shown_level(tone.heard.level_db),
        });
        Some(Pilot { sends, listens, crossed: session.map(Session::on_tone_channel).unwrap_or_default() })
    }
}

impl super::Watching {
    fn output_plays(&self) -> bool {
        self.sound() == Sound::Plays
    }
}

#[cfg(test)]
mod tests {
    use jq_audio::Heard;

    use super::*;
    use crate::session::InputState;

    #[test]
    fn a_missing_tone_counts_only_if_it_is_sent_and_the_input_is_well() {
        let running = InputState { status: InputStatus::Running, ..InputState::default() };
        let of = |other, own| ToneIn {
            input: running.clone(),
            heard: Heard { other, own, ..Heard::default() },
            unsure: false,
        };
        let (never, heard, gone) = (Sense::Never, Sense::Heard, Sense::Gone);
        assert_eq!(hears(&of(never, never), true), Hears::Nothing);
        assert_eq!(hears(&of(heard, never), false), Hears::Other);
        assert_eq!(hears(&of(heard, heard), true), Hears::Both);
        assert_eq!(hears(&of(never, heard), true), Hears::Itself);
        assert_eq!(hears(&of(gone, heard), true), Hears::Itself);
        assert_eq!(hears(&of(gone, never), true), Hears::Gone);
        assert_eq!(hears(&of(gone, gone), false), Hears::Stopped);
        assert_eq!(hears(&ToneIn { unsure: true, ..of(gone, never) }, true), Hears::Unsure);
        assert_eq!(hears(&ToneIn { unsure: true, ..of(heard, never) }, true), Hears::Other);
        let lost = InputState { status: InputStatus::Opening, ..InputState::default() };
        assert_eq!(hears(&ToneIn { input: lost, ..of(gone, never) }, true), Hears::Nothing);
    }

    #[test]
    fn the_two_never_have_the_same_tone_and_a_level_does_not_flicker() {
        let [primary, backup] =
            [RedundancyRole::Primary, RedundancyRole::Backup].map(|role| tones_of(role, false));
        assert_eq!(primary, (backup.1, backup.0));
        assert_ne!(primary.0, primary.1);
        let mut tones = Tones::default();
        let shown = [-20.4, -20.6, -20.4, -21.0, -20.5].map(|db| tones.shown_level(Some(db)));
        assert_eq!(shown, [-20, -20, -20, -21, -21].map(Some));
        assert_eq!(tones.shown_level(None), None);
    }
}
