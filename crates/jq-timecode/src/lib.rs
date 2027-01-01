//! Timecode as plain arithmetic: the frame rates there are ([`FrameRate`]) and the addresses they count ([`Address`]),
//! shared by the show, which stores both, and the engine, which sends them. Nothing here allocates but what makes text.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

const MINUTES_A_DAY: i64 = 24 * 60;
/// Drop-frame counting leaves out so many addresses at the start of each minute but every tenth one.
const DROPPED: i64 = 2;

/// How many frames are counted to a second, and how long these really take. The receiver has to be set to the same one:
/// the timecode itself only says the count (LTC not even that).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrameRate {
    #[serde(rename = "23.976")]
    F23_976,
    #[serde(rename = "24")]
    F24,
    #[serde(rename = "24.975")]
    F24_975,
    #[default]
    #[serde(rename = "25")]
    F25,
    #[serde(rename = "29.97")]
    F29_97,
    #[serde(rename = "29.97 drop")]
    F29_97Drop,
    #[serde(rename = "30")]
    F30,
    #[serde(rename = "30 drop")]
    F30Drop,
}

impl FrameRate {
    pub const ALL: [Self; 8] = [
        Self::F23_976,
        Self::F24,
        Self::F24_975,
        Self::F25,
        Self::F29_97,
        Self::F29_97Drop,
        Self::F30,
        Self::F30Drop,
    ];

    /// The frames counted to a second.
    pub const fn count(self) -> u32 {
        match self {
            Self::F23_976 | Self::F24 => 24,
            Self::F24_975 | Self::F25 => 25,
            Self::F29_97 | Self::F29_97Drop | Self::F30 | Self::F30Drop => 30,
        }
    }

    /// Some addresses are left out, so that 29.97 frames a second stay with the clock.
    pub const fn drops(self) -> bool {
        matches!(self, Self::F29_97Drop | Self::F30Drop)
    }

    /// The frames run slower than they are counted, by 1000 to 1001, as in video.
    pub const fn is_video_speed(self) -> bool {
        matches!(self, Self::F23_976 | Self::F24_975 | Self::F29_97 | Self::F29_97Drop)
    }

    /// Frames in a second of real time.
    pub fn per_second(self) -> f64 {
        let count = f64::from(self.count());
        if self.is_video_speed() { count * 1000.0 / 1001.0 } else { count }
    }

    /// Its addresses stay with the time of day. The others fall behind it or run ahead by 3.6 s an hour.
    pub const fn stays_with_the_clock(self) -> bool {
        self.drops() == self.is_video_speed()
    }

    /// The addresses there are, after which it begins again at 00:00:00:00.
    pub const fn frames_a_day(self) -> i64 {
        MINUTES_A_DAY * 60 * self.count() as i64 - self.dropped_by(MINUTES_A_DAY)
    }

    const fn dropped_by(self, minutes: i64) -> i64 {
        if self.drops() { DROPPED * (minutes - minutes / 10) } else { 0 }
    }

    /// Which frame of the day has the address, from 0. One that this rate does not count is the nearest it does.
    pub fn frame_of(self, address: Address) -> i64 {
        let Address { hours, minutes, seconds, frames } = address;
        let minutes = i64::from(hours) * 60 + i64::from(minutes);
        let count = i64::from(self.count());
        let mut frame = i64::from(frames).min(count - 1);
        if self.drops() && seconds == 0 && minutes % 10 != 0 {
            frame = frame.max(DROPPED);
        }
        (minutes * 60 + i64::from(seconds)) * count + frame - self.dropped_by(minutes)
    }

    /// `address` if this rate counts it, otherwise the nearest it does.
    pub fn counted(self, address: Address) -> Address {
        self.address_of(self.frame_of(address))
    }

    /// The address of a frame, counted on over midnight.
    pub fn address_of(self, frame: i64) -> Address {
        let count = i64::from(self.count());
        let mut label = frame.rem_euclid(self.frames_a_day());
        if self.drops() {
            // Ten minutes are one that counts all and nine that do not.
            let whole = 60 * count;
            let (tens, rest) = (label / (10 * whole - 9 * DROPPED), label % (10 * whole - 9 * DROPPED));
            let dropped = if rest < whole { 0 } else { 1 + (rest - whole) / (whole - DROPPED) };
            label += DROPPED * (9 * tens + dropped);
        }
        let seconds = label / count;
        Address {
            hours: (seconds / 3600) as u8,
            minutes: (seconds / 60 % 60) as u8,
            seconds: (seconds % 60) as u8,
            frames: (label % count) as u8,
        }
    }

    /// The frame sent at a time of day (seconds since midnight), with its fraction. Of a rate that does not stay with the
    /// clock: the one whose address is that time.
    pub fn frame_at(self, time_of_day: f64) -> f64 {
        let time = time_of_day.rem_euclid(86_400.0);
        if self.stays_with_the_clock() {
            return time * self.per_second();
        }
        let whole = time as u32;
        let address = Address {
            hours: (whole / 3600) as u8,
            minutes: (whole / 60 % 60) as u8,
            seconds: (whole % 60) as u8,
            frames: 0,
        };
        self.frame_of(address) as f64 + time.fract() * f64::from(self.count())
    }

    /// As it is written: "29.97 drop".
    pub const fn name(self) -> &'static str {
        match self {
            Self::F23_976 => "23.976",
            Self::F24 => "24",
            Self::F24_975 => "24.975",
            Self::F25 => "25",
            Self::F29_97 => "29.97",
            Self::F29_97Drop => "29.97 drop",
            Self::F30 => "30",
            Self::F30Drop => "30 drop",
        }
    }
}

/// An address of timecode, HH:MM:SS:FF, always within a day and with at most 30 frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Address {
    hours: u8,
    minutes: u8,
    seconds: u8,
    frames: u8,
}

/// Something that is no [`Address`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAnAddress;

impl fmt::Display for NotAnAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a timecode address (HH:MM:SS:FF)")
    }
}

impl std::error::Error for NotAnAddress {}

impl Address {
    /// 01:00:00:00, where timecode usually begins.
    pub const ONE: Self = Self { hours: 1, minutes: 0, seconds: 0, frames: 0 };

    pub const fn new(hours: u8, minutes: u8, seconds: u8, frames: u8) -> Option<Self> {
        if hours < 24 && minutes < 60 && seconds < 60 && frames < 30 {
            Some(Self { hours, minutes, seconds, frames })
        } else {
            None
        }
    }

    pub const fn hours(self) -> u8 {
        self.hours
    }

    pub const fn minutes(self) -> u8 {
        self.minutes
    }

    pub const fn seconds(self) -> u8 {
        self.seconds
    }

    pub const fn frames(self) -> u8 {
        self.frames
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}:{:02}:{:02}", self.hours, self.minutes, self.seconds, self.frames)
    }
}

impl FromStr for Address {
    type Err = NotAnAddress;

    /// Takes what is usually written: `:`, `;` or `.` between the parts, or eight digits. What is left out at the end is 0:
    /// "1:30" is 01:30:00:00.
    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        let text = text.trim();
        let mut parts = [0; 4];
        if text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_digit()) {
            for (i, part) in parts.iter_mut().enumerate() {
                *part = text[2 * i..2 * i + 2].parse().map_err(|_| NotAnAddress)?;
            }
        } else {
            let mut given = text.split([':', ';', '.']);
            for part in &mut parts {
                let Some(text) = given.next() else { break };
                if text.is_empty() || text.len() > 2 || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err(NotAnAddress);
                }
                *part = text.parse().map_err(|_| NotAnAddress)?;
            }
            if given.next().is_some() {
                return Err(NotAnAddress);
            }
        }
        let [hours, minutes, seconds, frames] = parts;
        Self::new(hours, minutes, seconds, frames).ok_or(NotAnAddress)
    }
}

impl From<Address> for String {
    fn from(address: Address) -> Self {
        address.to_string()
    }
}

impl TryFrom<String> for Address {
    type Error = NotAnAddress;

    fn try_from(text: String) -> Result<Self, NotAnAddress> {
        text.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(text: &str) -> Address {
        text.parse().unwrap()
    }

    /// Every address of a day there and back, each once and one after the other.
    #[test]
    fn a_day_is_counted_through() {
        for rate in FrameRate::ALL {
            let mut expected = Address::default();
            for frame in 0..rate.frames_a_day() {
                let here = rate.address_of(frame);
                assert_eq!(here, expected, "{} at {frame}", rate.name());
                assert_eq!(rate.frame_of(here), frame, "{} at {here}", rate.name());
                expected.frames += 1;
                if u32::from(expected.frames) == rate.count() {
                    (expected.frames, expected.seconds) = (0, expected.seconds + 1);
                }
                if expected.seconds == 60 {
                    (expected.seconds, expected.minutes) = (0, expected.minutes + 1);
                    if rate.drops() && expected.minutes % 10 != 0 {
                        expected.frames = 2;
                    }
                }
                if expected.minutes == 60 {
                    (expected.minutes, expected.hours) = (0, (expected.hours + 1) % 24);
                }
            }
            assert_eq!(expected, Address::default(), "{}: the day ends at midnight", rate.name());
            assert_eq!(rate.address_of(rate.frames_a_day()), Address::default());
            assert_eq!(rate.frame_of(rate.address_of(-1)), rate.frames_a_day() - 1);
        }
    }

    #[test]
    fn an_address_that_is_not_counted_is_the_next_one() {
        let drop = FrameRate::F29_97Drop;
        assert_eq!(drop.address_of(drop.frame_of(address("00:01:00:00"))), address("00:01:00:02"));
        assert_eq!(drop.address_of(drop.frame_of(address("00:10:00:00"))), address("00:10:00:00"));
        assert_eq!(
            FrameRate::F25.address_of(FrameRate::F25.frame_of(address("10:00:00:29"))),
            address("10:00:00:24")
        );
    }

    /// Those that stay with the clock show the time of day all day, the others where they start.
    #[test]
    fn the_time_of_day_is_the_address() {
        let seconds = |address: Address| {
            f64::from(address.hours) * 3600.0 + f64::from(address.minutes) * 60.0 + f64::from(address.seconds)
        };
        for rate in FrameRate::ALL {
            for time in [0.0, 59.99, 60.5, 3600.0, 45_296.75, 86_399.5] {
                let there = seconds(rate.address_of(rate.frame_at(time) as i64));
                assert!((there - time).abs() < 1.1, "{}: {there} at {time}", rate.name());
            }
            let hour = seconds(rate.address_of((3600.0 * rate.per_second()).round() as i64)) - 3600.0;
            assert_eq!(hour.abs() < 0.1, rate.stays_with_the_clock(), "{}: {hour}", rate.name());
        }
    }

    #[test]
    fn addresses_are_read_as_they_are_written() {
        for (text, there) in [
            ("01:02:03:04", "01:02:03:04"),
            ("1:2:3:4", "01:02:03:04"),
            ("01:02:03;04", "01:02:03:04"),
            ("01020304", "01:02:03:04"),
            (" 10:30 ", "10:30:00:00"),
        ] {
            assert_eq!(address(text).to_string(), there);
        }
        for text in [
            "",
            "24:00:00:00",
            "00:60:00:00",
            "0:0:0:30",
            "1:2:3:4:5",
            "1::2",
            "a",
            "-1:0",
            "001:0",
            "0102030é",
        ] {
            assert_eq!(text.parse::<Address>(), Err(NotAnAddress), "{text}");
        }
        assert_eq!(serde_json::to_string(&Address::ONE).unwrap(), "\"01:00:00:00\"");
        assert_eq!(serde_json::from_str::<Address>("\"10:00:00:12\"").unwrap(), address("10:00:00:12"));
        for rate in FrameRate::ALL {
            assert_eq!(serde_json::to_string(&rate).unwrap(), format!("\"{}\"", rate.name()));
        }
    }
}
