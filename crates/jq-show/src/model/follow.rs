//! What starts after a cue ([`Follow`]) and how often it plays ([`Repeat`]).

use serde::{Deserialize, Serialize};

use super::CueId;
use super::written::omit_in_file;

/// Whether the next cue starts by itself, and when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Follow {
    pub active: bool,
    /// Kept without `active`, but without effect.
    pub when: FollowWhen,
}

impl Follow {
    pub fn new(when: FollowWhen) -> Self {
        Self { active: true, when }
    }
}

/// The moment the next cue starts. Points that do not suit the cue's type
/// are not refused but read as the nearest that does ([`super::Cue::effective_follow`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum FollowWhen {
    /// Together with this cue.
    Start,
    /// Seconds after this cue started.
    After { secs: f64 },
    /// Once this cue's fade-in is done.
    AfterFadeIn,
    /// Once this cue has ended.
    #[default]
    End,
    /// When this cue's end fade begins.
    BeforeFadeOut,
    /// Seconds before this cue's end.
    BeforeEnd { secs: f64 },
    /// Seconds after this cue has ended.
    AfterEnd { secs: f64 },
    /// When the exit-loop cue's target actually leaves its loop: the first
    /// target to do so (`None`) or this sound cue inside the target.
    LoopExit {
        #[serde(default, skip_serializing_if = "omit_in_file")]
        of: Option<CueId>,
    },
}

impl FollowWhen {
    /// The seconds of a point that has some.
    pub fn secs(self) -> Option<f64> {
        match self {
            Self::After { secs } | Self::BeforeEnd { secs } | Self::AfterEnd { secs } => Some(secs),
            _ => None,
        }
    }
}

/// The kind of a [`FollowWhen`], without its seconds or loop exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FollowKind {
    Start,
    After,
    AfterFadeIn,
    End,
    BeforeFadeOut,
    BeforeEnd,
    AfterEnd,
    LoopExit,
}

impl FollowKind {
    pub fn of(at: FollowWhen) -> Self {
        match at {
            FollowWhen::Start => Self::Start,
            FollowWhen::After { .. } => Self::After,
            FollowWhen::AfterFadeIn => Self::AfterFadeIn,
            FollowWhen::End => Self::End,
            FollowWhen::BeforeFadeOut => Self::BeforeFadeOut,
            FollowWhen::BeforeEnd { .. } => Self::BeforeEnd,
            FollowWhen::AfterEnd { .. } => Self::AfterEnd,
            FollowWhen::LoopExit { .. } => Self::LoopExit,
        }
    }

    /// A point of this kind, keeping the seconds, or the cue whose loop it waits for, of `from` where both have some.
    pub fn point(self, from: FollowWhen) -> FollowWhen {
        let secs = from.secs();
        match self {
            Self::Start => FollowWhen::Start,
            Self::After => FollowWhen::After { secs: secs.unwrap_or(5.0) },
            Self::AfterFadeIn => FollowWhen::AfterFadeIn,
            Self::End => FollowWhen::End,
            Self::BeforeFadeOut => FollowWhen::BeforeFadeOut,
            Self::BeforeEnd => FollowWhen::BeforeEnd { secs: secs.unwrap_or(2.0) },
            Self::AfterEnd => FollowWhen::AfterEnd { secs: secs.unwrap_or(2.0) },
            Self::LoopExit => match from {
                FollowWhen::LoopExit { of } => FollowWhen::LoopExit { of },
                _ => FollowWhen::LoopExit { of: None },
            },
        }
    }
}

/// How often a cue repeats or a sound cue's range loops. Stored as the number of passes (0 and 1 = off) or the string
/// `"forever"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// At least 2.
    Times(u32),
    Forever,
}

impl Repeat {
    /// The number of passes, 0 for off; `None` = until stopped.
    pub fn passes(self) -> Option<u32> {
        match self {
            Repeat::Off => Some(0),
            Repeat::Times(n) => Some(n),
            Repeat::Forever => None,
        }
    }

    /// As many passes (0 and 1 = off); `None` = until stopped.
    pub fn of_passes(passes: Option<u32>) -> Self {
        match passes {
            Some(0 | 1) => Repeat::Off,
            Some(n) => Repeat::Times(n),
            None => Repeat::Forever,
        }
    }

    /// Jumps back to the start after the first pass; `None` = until stopped.
    pub fn repeats(self) -> Option<u32> {
        self.passes().map(|n| n.saturating_sub(1))
    }
}

impl Serialize for Repeat {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Repeat::Off => s.serialize_u32(0),
            Repeat::Times(n) => s.serialize_u32(*n),
            Repeat::Forever => s.serialize_str("forever"),
        }
    }
}

impl<'de> Deserialize<'de> for Repeat {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Count(u32),
            Word(String),
        }
        match Raw::deserialize(d)? {
            Raw::Count(n) => Ok(Repeat::of_passes(Some(n))),
            Raw::Word(w) if w == "forever" => Ok(Repeat::Forever),
            Raw::Word(w) => Err(serde::de::Error::custom(format!("unknown repeat \"{w}\""))),
        }
    }
}
