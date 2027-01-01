//! Timecode that cues send, for lighting desks, recorders and other programs to follow: of a sound cue
//! ([`SoundTimecode`]) and of a cue that sends nothing else ([`TimecodeCue`]). The frame rate is the show's
//! ([`Show::timecode_rate`]), where it goes out is up to the settings of each machine.

use std::fmt;
use std::str::FromStr;

pub use jq_timecode::{Address, FrameRate, NotAnAddress};
use serde::{Deserialize, Serialize};

use crate::model::{Cue, CueKind, Repeat, Show, SoundCue, omit_in_file, writing_file};

fn default_start() -> Address {
    Address::ONE
}

fn omit_default_start(start: &Address) -> bool {
    writing_file() && *start == default_start()
}

fn omit_default_cue_start(start: &TimecodeStart) -> bool {
    writing_file() && *start == TimecodeStart::default()
}

/// The timecode a sound cue sends: it follows the place in the cue that is heard, at the cue's speed.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundTimecode {
    /// The address at the cue's start.
    #[serde(default = "default_start", skip_serializing_if = "omit_default_start")]
    pub start: Address,
    /// Of its loop or its vamps.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub on_pass: OnPass,
}

impl Default for SoundTimecode {
    fn default() -> Self {
        Self { start: default_start(), on_pass: OnPass::default() }
    }
}

/// What the timecode does when a loop or a vamp begins again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnPass {
    /// Goes back with the music: each place in the cue has one address.
    #[default]
    JumpBack,
    /// Counts on: what comes after the loop has an address that depends on how long it ran.
    RunOn,
}

/// Sends timecode without a sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimecodeCue {
    #[serde(default, skip_serializing_if = "omit_default_cue_start")]
    pub start: TimecodeStart,
    /// Seconds until it ends; `None` = it runs until it is stopped.
    #[serde(default, skip_serializing_if = "omit_in_file")]
    pub duration: Option<f64>,
}

impl TimecodeCue {
    /// Seconds it lasts, if it ends by itself: never negative, and none for a duration that is no number.
    pub fn length(&self) -> Option<f64> {
        self.duration.filter(|secs| secs.is_finite()).map(|secs| secs.max(0.0))
    }
}

/// What a timecode cue begins with. In the file a text: the address, or "time_of_day".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum TimecodeStart {
    At(Address),
    /// The local time, for as long as the cue runs.
    TimeOfDay,
}

const TIME_OF_DAY: &str = "time_of_day";

impl Default for TimecodeStart {
    fn default() -> Self {
        Self::At(default_start())
    }
}

impl fmt::Display for TimecodeStart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At(address) => address.fmt(f),
            Self::TimeOfDay => f.write_str(TIME_OF_DAY),
        }
    }
}

impl FromStr for TimecodeStart {
    type Err = NotAnAddress;

    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        if text == TIME_OF_DAY { Ok(Self::TimeOfDay) } else { text.parse().map(Self::At) }
    }
}

impl From<TimecodeStart> for String {
    fn from(start: TimecodeStart) -> Self {
        start.to_string()
    }
}

impl TryFrom<String> for TimecodeStart {
    type Error = NotAnAddress;

    fn try_from(text: String) -> Result<Self, NotAnAddress> {
        text.parse()
    }
}

impl SoundCue {
    /// Whether something of it is played more than once, by its loop or a vamp.
    pub fn has_passes(&self) -> bool {
        !self.vamps.is_empty() || self.loop_mode.repeats() != Some(0)
    }

    /// Whether its timecode counts on for as long as somebody lets a loop run, so that no address after it is fixed.
    pub fn timecode_is_open(&self) -> bool {
        self.timecode.is_some_and(|timecode| timecode.on_pass == OnPass::RunOn) && self.loops_on()
    }

    /// Seconds of cue time its timecode counts; of one that [is open](Self::timecode_is_open) those that are sure to come.
    fn timecode_secs(&self, file_secs: f64) -> f64 {
        let range = self.range_secs(file_secs).max(0.0);
        let counts_on = self.timecode.is_some_and(|timecode| timecode.on_pass == OnPass::RunOn);
        match self.loop_mode {
            Repeat::Times(_) if counts_on && self.vamps.is_empty() => {
                let repeats = f64::from(self.loop_mode.repeats().unwrap_or(0));
                range + repeats * (range + self.pass_gap(range))
            }
            _ => range,
        }
    }
}

/// Addresses a cue sends, as frames of the day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimecodeSpan {
    from: i64,
    frames: i64,
    day: i64,
}

impl TimecodeSpan {
    /// Whether one address at least is in both.
    pub fn overlaps(self, other: Self) -> bool {
        // From one's start on to the other's, over midnight.
        let ahead = |from: i64, to: i64| (to - from).rem_euclid(self.day);
        self.frames > 0
            && other.frames > 0
            && (ahead(self.from, other.from) < self.frames || ahead(other.from, self.from) < other.frames)
    }
}

impl Cue {
    /// Whether it sends timecode itself.
    pub fn sends_timecode(&self) -> bool {
        match &self.kind {
            CueKind::Sound(sound) => sound.timecode.is_some(),
            CueKind::Timecode(_) => true,
            _ => false,
        }
    }

    /// The addresses it is known to send. None for one that sends the time of day or until it is stopped, as that says
    /// nothing. `file_secs`: of a sound cue's file.
    pub fn timecode_span(&self, rate: FrameRate, file_secs: Option<f64>) -> Option<TimecodeSpan> {
        let (start, secs) = match &self.kind {
            CueKind::Sound(sound) => (sound.timecode?.start, sound.timecode_secs(file_secs?)),
            CueKind::Timecode(cue) => {
                let TimecodeStart::At(start) = cue.start else { return None };
                (start, cue.length()?)
            }
            _ => return None,
        };
        // (The last one may be half a frame by rounding.)
        let frames = (secs * rate.per_second() - 0.5).ceil().max(0.0) as i64;
        Some(TimecodeSpan { from: rate.frame_of(start), frames, day: rate.frames_a_day() })
    }
}

impl Show {
    /// Whether any cue sends timecode.
    pub fn sends_timecode(&self) -> bool {
        self.all().into_iter().any(Cue::sends_timecode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Vamp;

    fn sound(start: &str, change: impl FnOnce(&mut SoundCue)) -> Cue {
        let timecode = SoundTimecode { start: start.parse().unwrap(), ..SoundTimecode::default() };
        let mut sound = SoundCue { timecode: Some(timecode), ..SoundCue::new("a.wav") };
        change(&mut sound);
        Cue::new(CueKind::Sound(sound))
    }

    fn cue(start: &str, duration: Option<f64>) -> Cue {
        Cue::new(CueKind::Timecode(TimecodeCue { start: start.parse().unwrap(), duration }))
    }

    /// Of files of 10 s.
    fn overlap(one: &Cue, other: &Cue) -> bool {
        let span = |cue: &Cue| cue.timecode_span(FrameRate::F25, Some(10.0)).unwrap();
        let (one, other) = (span(one), span(other));
        assert_eq!(one.overlaps(other), other.overlaps(one));
        one.overlaps(other)
    }

    /// An exclusive or a ducking cue leaves timecode alone that plays without a sound.
    #[test]
    fn timecode_cues_ignore_the_others() {
        let (clock, song) = (cue("01:00:00:00", None), sound("02:00:00:00", |_| {}));
        let id = clock.id;
        let show = Show { cues: vec![clock, song], ..Show::default() };
        assert_eq!(show.ignoring_others().into_iter().collect::<Vec<_>>(), [id]);
    }

    #[test]
    fn a_start_is_an_address_or_the_time_of_day() {
        for (start, text) in
            [(TimecodeStart::default(), "\"01:00:00:00\""), (TimecodeStart::TimeOfDay, "\"time_of_day\"")]
        {
            assert_eq!(serde_json::to_string(&start).unwrap(), text);
            assert_eq!(serde_json::from_str::<TimecodeStart>(text).unwrap(), start);
        }
        assert!(serde_json::from_str::<TimecodeStart>("\"noon\"").is_err());
    }

    #[test]
    fn one_after_the_other_does_not_overlap() {
        let plain = |start: &str| sound(start, |_| {});
        assert!(!overlap(&plain("01:00:00:00"), &plain("01:00:10:00")));
        assert!(overlap(&plain("01:00:00:00"), &plain("01:00:09:24")));
        assert!(overlap(&plain("01:00:00:00"), &plain("01:00:00:00")));
        assert!(overlap(&plain("23:59:55:00"), &plain("00:00:04:24")), "over midnight");
        assert!(!overlap(&plain("23:59:55:00"), &plain("00:00:05:00")));
        assert!(overlap(&plain("01:00:00:00"), &cue("00:59:00:00", Some(61.0))));
        assert!(!overlap(&plain("01:00:00:00"), &cue("00:59:00:00", Some(60.0))));
        assert!(!overlap(&plain("01:00:00:00"), &cue("01:00:05:00", Some(0.0))));
    }

    #[test]
    fn a_loop_takes_more_addresses_only_if_it_runs_on() {
        let looped = |on_pass, loop_mode, gap| {
            sound("01:00:00:00", |sound| {
                sound.timecode.as_mut().unwrap().on_pass = on_pass;
                (sound.loop_mode, sound.loop_gap) = (loop_mode, gap);
            })
        };
        let next = |secs: &str| sound(&format!("01:00:{secs}:00"), |_| {});
        assert!(!overlap(&looped(OnPass::JumpBack, Repeat::Times(3), 0.0), &next("10")));
        assert!(overlap(&looped(OnPass::RunOn, Repeat::Times(3), 1.0), &next("31")));
        assert!(!overlap(&looped(OnPass::RunOn, Repeat::Times(3), 1.0), &next("32")));
        // How far an endless one gets nobody knows.
        assert!(!overlap(&looped(OnPass::RunOn, Repeat::Forever, 0.0), &next("10")));

        let open = |cue: &Cue| matches!(&cue.kind, CueKind::Sound(sound) if sound.timecode_is_open());
        assert!(open(&looped(OnPass::RunOn, Repeat::Forever, 0.0)));
        assert!(!open(&looped(OnPass::RunOn, Repeat::Times(3), 0.0)));
        assert!(!open(&looped(OnPass::JumpBack, Repeat::Forever, 0.0)));
        let vamp = sound("01:00:00:00", |sound| {
            sound.timecode.as_mut().unwrap().on_pass = OnPass::RunOn;
            sound.vamps = vec![Vamp { start: 1.0, end: 2.0 }];
        });
        assert!(open(&vamp));
    }

    #[test]
    fn what_has_no_known_addresses_has_no_span() {
        let rate = FrameRate::default();
        assert!(cue("time_of_day", Some(10.0)).timecode_span(rate, None).is_none());
        assert!(cue("01:00:00:00", None).timecode_span(rate, None).is_none());
        assert!(sound("01:00:00:00", |_| {}).timecode_span(rate, None).is_none(), "the file is not known");
        let plain = Cue::new(CueKind::Sound(SoundCue::new("a.wav")));
        assert!(plain.timecode_span(rate, Some(10.0)).is_none() && !plain.sends_timecode());
    }

    /// It is no sound: what acts on those leaves it alone, and it is stopped and paused like any cue.
    #[test]
    fn a_timecode_cue_is_no_sound() {
        use crate::model::ControlKind::*;
        let timecode = cue("01:00:00:00", None);
        assert!(!timecode.is_sounding() && !timecode.makes_sound() && !timecode.accepts_control_changes());
        assert!(timecode.has_voice() && !timecode.ends_by_itself());
        for kind in [StartStop, Pause] {
            assert!(kind.can_act_on(&timecode), "{kind:?}");
        }
        for kind in [Volume, Pan, Rate, Position, Effect, ExitLoop, Reset] {
            assert!(!kind.can_act_on(&timecode), "{kind:?}");
        }
        assert!(cue("time_of_day", Some(5.0)).ends_by_itself());
    }
}
