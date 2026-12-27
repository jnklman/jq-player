//! What of the other computer counts as a failure, and what the backup does about it: only rules, without link, show or
//! clock.
//!
//! A silent connection looks the same whether a cable was pulled or the primary is dead, and in the first case two
//! computers would send every MIDI and OSC cue. So a backup takes over by itself only if the primary itself reports a
//! failure, or if its pilot tone has gone along with the connection.

use std::time::{Duration, Instant};

use jq_core::TakeoverMode;
use serde::{Deserialize, Serialize};

/// Whether the pilot tone of the other computer is heard on an input of this one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tone {
    /// None is listened for, it has not been heard steadily yet, or the input is not there.
    #[default]
    Unknown,
    Heard,
    /// It was, and is not any more.
    Gone,
}

/// How the audio output of a computer is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Sound {
    /// No show is open, so neither is an output.
    #[default]
    Closed,
    /// It has not played yet with the device that is set, as that is not there or none is wanted.
    Absent,
    Plays,
    /// The device played and is gone; the cues go on in silence.
    Lost,
    /// The device is there, but its driver has stopped asking for sound.
    Stands,
}

/// The connection to the primary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    There,
    /// It has ended from one moment to the next.
    Closed,
    /// Nothing was heard any more.
    Silent,
    /// The program there was closed, or runs but does not take this one: nothing has failed.
    Left,
}

/// All that is known of the primary at a moment.
#[derive(Clone, Copy, Debug)]
pub struct Senses {
    pub line: Line,
    /// How long its show thread had not moved, by the last heartbeat, and whether it waits for a driver or a show.
    pub idle: Duration,
    pub waits: bool,
    pub sound: Sound,
    pub tone: Tone,
    /// This computer's own output plays: only then is it any help against a lost one there.
    pub own_sound: bool,
}

/// What has happened to the primary, as far as can be told from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Failure {
    /// The connection ended from one moment to the next, as when the program crashes. Its tone is not listened for.
    Crashed,
    /// Nothing comes from it any more: the computer is dead, or the network. Its tone is not listened for.
    Silent,
    /// Neither the connection nor the pilot tone is there.
    Dead,
    /// The program is there but stands still: it takes no commands, and sends no MIDI and OSC.
    Hangs,
    /// It has lost its audio output, as it says itself.
    SoundLost,
    /// The driver of its audio output has stopped, as it says itself.
    SoundStands,
    /// Only the pilot tone is gone: the output there is silent, wrongly routed, or the cable has come off.
    ToneGone,
}

/// What a backup does about a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Only shows it.
    Shows,
    Asks,
    TakesOver,
}

/// A connection that is back within this time was never gone, and neither was the tone.
const GAP: Duration = Duration::from_secs(1);
/// A show thread that has not moved for so long hangs, if it does not say what it waits for, ...
const HANGS: Duration = Duration::from_secs(2);
/// ... and in any case after this: a driver is waited for up to 10 s, and to change the output more than one may be.
const HANGS_WAITING: Duration = Duration::from_secs(30);
/// An audio output that is back within this time was not lost: the device is tried again every second.
const SOUND_GAP: Duration = Duration::from_secs(3);

/// Whether a show thread hangs that has not moved for `idle`.
pub fn hangs(idle: Duration, waits: bool) -> bool {
    idle >= if waits { HANGS_WAITING } else { HANGS }
}

/// Each thing that can be wrong by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sign {
    Line,
    Tone,
    Sound,
}

/// What is wrong with the primary, and what the user has said to it.
#[derive(Clone, Debug, Default)]
pub struct Alarm {
    signs: Vec<(Sign, Instant)>,
    /// Those that were there already when it began to follow again a primary that had been taken over by: whoever did that
    /// knew.
    known: Vec<Sign>,
    failure: Option<(Failure, Instant)>,
    /// The user goes on waiting in spite of this one.
    kept: Option<Failure>,
}

impl Alarm {
    /// The primary was given the lead by its user, with whatever is wrong with it now.
    pub fn accept(&mut self, senses: &Senses) {
        self.known = present(senses).collect();
        self.kept = None;
    }

    /// The question is not asked again until something else is wrong.
    pub fn keep_waiting(&mut self) {
        self.kept = self.failure.map(|(failure, _)| failure);
    }

    /// Nobody is followed (yet).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// What is wrong now, and since when. To be called again and again: what lasts only a moment does not count.
    pub fn look(&mut self, senses: &Senses, now: Instant) -> Option<(Failure, Instant)> {
        // (Without a connection nothing is heard of its output.)
        let unheard = |sign: &Sign| *sign == Sign::Sound && senses.line != Line::There;
        self.known.retain(|sign| unheard(sign) || present(senses).any(|is| is == *sign));
        self.signs.retain(|(sign, _)| present(senses).any(|is| is == *sign));
        for sign in present(senses).filter(|sign| !self.known.contains(sign)) {
            if !self.signs.iter().any(|(is, _)| *is == sign) {
                self.signs.push((sign, now));
            }
        }
        let found = self.find(senses, now);
        self.failure = match (self.failure, found) {
            (Some((before, since)), Some((failure, _))) if before == failure => Some((failure, since)),
            (_, found) => found,
        };
        if self.failure.map(|(failure, _)| failure) != self.kept {
            self.kept = None;
        }
        self.failure
    }

    fn find(&self, senses: &Senses, now: Instant) -> Option<(Failure, Instant)> {
        let since = |sign: Sign| self.signs.iter().find(|(is, _)| *is == sign).map(|(_, since)| *since);
        let lasting = |sign, gap| since(sign).filter(|since| now.saturating_duration_since(*since) >= gap);
        if senses.line != Line::There {
            let since = lasting(Sign::Line, GAP)?;
            let failure = match (senses.tone, senses.line) {
                // It plays, so it is the network.
                (Tone::Heard, _) => return None,
                // (Within a moment that is certain.)
                (Tone::Gone, _) => return lasting(Sign::Tone, GAP).map(|_| (Failure::Dead, since)),
                (Tone::Unknown, Line::Silent) => Failure::Silent,
                (Tone::Unknown, _) => Failure::Crashed,
            };
            return Some((failure, since));
        }
        if hangs(senses.idle, senses.waits) {
            return Some((Failure::Hangs, now.checked_sub(senses.idle).unwrap_or(now)));
        }
        if let Some(since) = lasting(Sign::Sound, SOUND_GAP) {
            let stands = senses.sound == Sound::Stands;
            return Some((if stands { Failure::SoundStands } else { Failure::SoundLost }, since));
        }
        lasting(Sign::Tone, GAP).map(|since| (Failure::ToneGone, since))
    }

    /// What [`Self::look`] has found last.
    pub fn failure(&self) -> Option<(Failure, Instant)> {
        self.failure
    }

    /// What is done about what [`Self::look`] has found last.
    pub fn decide(&self, mode: TakeoverMode, senses: &Senses) -> Option<Decision> {
        let (failure, _) = self.failure?;
        let is_kept = self.kept == Some(failure);
        Some(match mode {
            _ if is_kept => Decision::Shows,
            TakeoverMode::Manual => Decision::Shows,
            TakeoverMode::Automatic if is_certain(failure, senses) => Decision::TakesOver,
            TakeoverMode::Ask | TakeoverMode::Automatic => Decision::Asks,
        })
    }
}

fn present(senses: &Senses) -> impl Iterator<Item = Sign> + use<> {
    let line = matches!(senses.line, Line::Closed | Line::Silent);
    let sound = senses.line == Line::There && matches!(senses.sound, Sound::Lost | Sound::Stands);
    // (A program that was closed takes its tone along.)
    let tone = senses.tone == Tone::Gone && senses.line != Line::Left;
    [(Sign::Line, line), (Sign::Tone, tone), (Sign::Sound, sound)]
        .into_iter()
        .filter_map(|(sign, is)| is.then_some(sign))
}

/// Whether a failure is reason enough to take over without asking.
fn is_certain(failure: Failure, senses: &Senses) -> bool {
    match failure {
        Failure::Dead | Failure::Hangs => true,
        // (Its tone comes from the same output: if that is heard, something is not as it seems.)
        Failure::SoundLost | Failure::SoundStands => senses.own_sound && senses.tone != Tone::Heard,
        Failure::Crashed | Failure::Silent | Failure::ToneGone => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TakeoverMode::{Ask, Automatic, Manual};

    const WELL: Senses = Senses {
        line: Line::There,
        idle: Duration::ZERO,
        waits: false,
        sound: Sound::Plays,
        tone: Tone::Unknown,
        own_sound: true,
    };
    const LONG: u64 = 60_000;

    /// What is found and decided after `senses` have lasted for `ms`, looked at every 50 ms.
    fn after(ms: u64, senses: Senses, mode: TakeoverMode) -> Option<(Failure, Decision)> {
        let (mut alarm, start) = (Alarm::default(), Instant::now());
        look_for(&mut alarm, start, ms, senses);
        Some((alarm.failure?.0, alarm.decide(mode, &senses)?))
    }

    fn look_for(alarm: &mut Alarm, start: Instant, ms: u64, senses: Senses) -> Instant {
        for i in 0..=ms / 50 {
            alarm.look(&senses, start + Duration::from_millis(i * 50));
        }
        start + Duration::from_millis(ms)
    }

    /// The table of what link and tone say together.
    #[test]
    fn link_and_tone_together() {
        for line in [Line::Closed, Line::Silent] {
            let of = |tone| Senses { line, tone, ..WELL };
            for mode in [Manual, Ask, Automatic] {
                assert_eq!(after(LONG, of(Tone::Heard), mode), None, "a network fault");
            }
            assert_eq!(after(LONG, of(Tone::Gone), Automatic), Some((Failure::Dead, Decision::TakesOver)));
            assert_eq!(after(LONG, of(Tone::Gone), Ask), Some((Failure::Dead, Decision::Asks)));
            assert_eq!(after(LONG, of(Tone::Gone), Manual), Some((Failure::Dead, Decision::Shows)));
            let alone = if line == Line::Silent { Failure::Silent } else { Failure::Crashed };
            for mode in [Ask, Automatic] {
                assert_eq!(after(LONG, of(Tone::Unknown), mode), Some((alone, Decision::Asks)));
            }
        }
        let of = |tone| Senses { tone, ..WELL };
        assert_eq!(after(LONG, of(Tone::Heard), Automatic), None);
        assert_eq!(after(LONG, of(Tone::Unknown), Automatic), None);
        for mode in [Ask, Automatic] {
            assert_eq!(after(LONG, of(Tone::Gone), mode), Some((Failure::ToneGone, Decision::Asks)));
        }
        let both = Senses { sound: Sound::Lost, ..of(Tone::Gone) };
        assert_eq!(after(LONG, both, Automatic), Some((Failure::SoundLost, Decision::TakesOver)));
    }

    #[test]
    fn what_the_primary_reports_itself() {
        for (sound, failure) in [(Sound::Lost, Failure::SoundLost), (Sound::Stands, Failure::SoundStands)] {
            let senses = Senses { sound, ..WELL };
            assert_eq!(after(LONG, senses, Automatic), Some((failure, Decision::TakesOver)));
            assert_eq!(after(LONG, senses, Ask), Some((failure, Decision::Asks)));
            // No help from here, or its tone says otherwise.
            for unsure in [Senses { own_sound: false, ..senses }, Senses { tone: Tone::Heard, ..senses }] {
                assert_eq!(after(LONG, unsure, Automatic), Some((failure, Decision::Asks)));
            }
        }
        for sound in [Sound::Absent, Sound::Closed] {
            assert_eq!(after(LONG, Senses { sound, ..WELL }, Automatic), None, "it never had any");
        }
        let idle = |ms| Senses { idle: Duration::from_millis(ms), ..WELL };
        assert_eq!(after(LONG, idle(1900), Automatic), None);
        assert_eq!(after(0, idle(2000), Automatic), Some((Failure::Hangs, Decision::TakesOver)));
        // It waits for a driver.
        assert_eq!(after(LONG, Senses { waits: true, ..idle(12_000) }, Automatic), None);
        assert_eq!(after(0, Senses { waits: true, ..idle(31_000) }, Ask).unwrap().0, Failure::Hangs);
    }

    #[test]
    fn what_lasts_a_moment_or_was_meant_is_no_failure() {
        let short = |line| Senses { line, tone: Tone::Gone, ..WELL };
        assert_eq!(after(950, short(Line::Silent), Automatic), None);
        assert_eq!(after(LONG, short(Line::Left), Automatic), None);
        assert_eq!(after(2950, Senses { sound: Sound::Lost, ..WELL }, Automatic), None);
        // Many short ones do not add up.
        let (mut alarm, mut now) = (Alarm::default(), Instant::now());
        for _ in 0..50 {
            now = look_for(&mut alarm, now, 900, short(Line::Closed));
            now = look_for(&mut alarm, now, 100, WELL);
            assert_eq!(alarm.failure, None);
        }
    }

    #[test]
    fn a_question_that_was_answered_comes_back_only_with_another_reason() {
        let (mut alarm, now) = (Alarm::default(), Instant::now());
        let silent = Senses { line: Line::Silent, ..WELL };
        let now = look_for(&mut alarm, now, 2000, silent);
        assert_eq!(alarm.decide(Automatic, &silent), Some(Decision::Asks));
        alarm.keep_waiting();
        let now = look_for(&mut alarm, now, LONG, silent);
        assert_eq!(alarm.decide(Automatic, &silent), Some(Decision::Shows));
        // Now the tone, which has been listened for meanwhile, is gone too.
        let dead = Senses { tone: Tone::Gone, ..silent };
        let now = look_for(&mut alarm, now, 2000, dead);
        assert_eq!(alarm.decide(Ask, &dead), Some(Decision::Asks));
        assert_eq!(alarm.decide(Automatic, &dead), Some(Decision::TakesOver));
        // Back, there is nothing to ask; gone again, there is.
        let now = look_for(&mut alarm, now, 100, WELL);
        assert_eq!((alarm.failure, alarm.decide(Ask, &WELL)), (None, None));
        look_for(&mut alarm, now, 2000, silent);
        assert_eq!(alarm.decide(Ask, &silent), Some(Decision::Asks));
    }

    /// Or the two would take over from each other for ever.
    #[test]
    fn whoever_takes_the_lead_back_knows_what_is_wrong() {
        let (mut alarm, now) = (Alarm::default(), Instant::now());
        let lost = Senses { sound: Sound::Lost, ..WELL };
        alarm.accept(&lost);
        let now = look_for(&mut alarm, now, LONG, lost);
        let now = look_for(&mut alarm, now, 500, Senses { line: Line::Closed, ..lost });
        let now = look_for(&mut alarm, now, LONG, lost);
        assert_eq!(alarm.failure, None);
        // It works again, and fails again.
        let now = look_for(&mut alarm, now, 100, WELL);
        look_for(&mut alarm, now, 4000, lost);
        assert_eq!(alarm.decide(Automatic, &lost), Some(Decision::TakesOver));
    }
}
