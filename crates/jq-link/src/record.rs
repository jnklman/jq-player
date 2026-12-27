//! What travels on the control connection: records of at most [`MAX_RECORD`] bytes, each a kind and its contents. A
//! longer message is spread over several, so that heartbeats find their way between them.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::Payload;
use crate::clock::Stamp;
use crate::error::Lost;

/// Fits, with what the encryption adds, a frame of the wire.
pub(crate) const MAX_RECORD: usize = 65_000;
/// Longest message, encoded.
pub(crate) const MAX_MESSAGE: usize = 64 << 20;
/// How deep a message may be nested, so that none is too deep for a thread's stack.
const MAX_DEPTH: usize = 256;

const BEAT: u8 = 0;
/// A part of a message with more to come.
const PART: u8 = 1;
/// The last part of a message, or of one of which only the latest counts.
const MESSAGE: u8 = 2;
const REPORT: u8 = 3;
const BYE: u8 = 4;

/// MessagePack with the fields' names.
pub(crate) fn encode<T: Serialize>(value: &T) -> Option<Vec<u8>> {
    rmp_serde::to_vec_named(value).ok()
}

/// `None` if it is not (only) that.
pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let mut rest = bytes;
    let mut from = rmp_serde::Deserializer::new(&mut rest);
    from.set_max_depth(MAX_DEPTH);
    let value = T::deserialize(&mut from).ok()?;
    rest.is_empty().then_some(value)
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Beat<B> {
    pub sent: Stamp,
    /// The last heartbeat from the other side: when it was sent there, and when it came here.
    pub heard: Option<(Stamp, Stamp)>,
    /// See [`crate::PeerBeat::idle`], in microseconds.
    pub idle: u64,
    pub value: B,
}

pub(crate) fn beat<B: Serialize>(beat: &Beat<B>) -> Option<Vec<u8>> {
    let mut record = vec![BEAT];
    record.extend(encode(beat)?);
    (record.len() <= MAX_RECORD).then_some(record)
}

pub(crate) fn bye() -> Vec<u8> {
    vec![BYE]
}

/// A message on its way out.
pub(crate) struct Parts {
    bytes: Vec<u8>,
    sent: usize,
    report: bool,
}

impl Parts {
    pub fn new<M: Serialize>(message: &M, report: bool) -> Option<Self> {
        let bytes = encode(message).filter(|bytes| bytes.len() <= MAX_MESSAGE)?;
        Some(Self { bytes, sent: 0, report })
    }

    /// The next record, and whether it is the last.
    pub fn next(&mut self) -> (Vec<u8>, bool) {
        let rest = self.bytes.get(self.sent..).unwrap_or_default();
        let part = &rest[..rest.len().min(MAX_RECORD - 1)];
        let last = part.len() == rest.len();
        let kind = match (last, self.report) {
            (false, _) => PART,
            (true, false) => MESSAGE,
            (true, true) => REPORT,
        };
        let mut record = Vec::with_capacity(part.len() + 1);
        record.push(kind);
        record.extend_from_slice(part);
        self.sent += part.len();
        (record, last)
    }
}

/// What a record has brought.
pub(crate) enum Arrived<M, B> {
    Beat(Beat<B>),
    Part,
    Message { message: M, report: bool, bytes: usize },
    Bye,
}

/// Puts the parts of messages together.
#[derive(Default)]
pub(crate) struct Joiner {
    parts: Vec<u8>,
}

impl Joiner {
    pub fn take<M: Payload, B: Payload>(&mut self, record: &[u8]) -> Result<Arrived<M, B>, Lost> {
        let (&kind, contents) = record.split_first().ok_or(Lost::Broken)?;
        match kind {
            BEAT => decode(contents).map(Arrived::Beat).ok_or(Lost::Broken),
            PART | MESSAGE | REPORT => {
                if self.parts.len() + contents.len() > MAX_MESSAGE {
                    return Err(Lost::Broken);
                }
                self.parts.extend_from_slice(contents);
                if kind == PART {
                    return Ok(Arrived::Part);
                }
                let whole = std::mem::take(&mut self.parts);
                let message = decode(&whole).ok_or(Lost::Broken)?;
                Ok(Arrived::Message { message, report: kind == REPORT, bytes: whole.len() })
            }
            BYE => Ok(Arrived::Bye),
            _ => Err(Lost::Broken),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind")]
    enum Told {
        Level { db: f32, until: Option<f64> },
        Names { names: BTreeMap<String, Vec<u32>> },
    }

    #[test]
    fn infinite_levels_and_tagged_enums_survive() {
        for told in [
            Told::Level { db: f32::NEG_INFINITY, until: Some(f64::INFINITY) },
            Told::Level { db: -0.1, until: None },
            Told::Names { names: BTreeMap::from([("bus".into(), vec![1, 70_000])]) },
        ] {
            assert_eq!(decode::<Told>(&encode(&told).unwrap()), Some(told));
        }
    }

    #[test]
    fn a_long_message_is_put_together_with_a_heartbeat_in_between() {
        let text = "x".repeat(200_000);
        let mut parts = Parts::new(&text, false).unwrap();
        let mut joiner = Joiner::default();
        let beat_record = beat(&Beat { sent: Stamp(1), heard: None, idle: 0, value: 7u8 }).unwrap();
        loop {
            let (record, last) = parts.next();
            assert!(record.len() <= MAX_RECORD);
            let arrived = joiner.take::<String, u8>(&record).unwrap();
            if last {
                assert!(
                    matches!(arrived, Arrived::Message { message, report: false, .. } if message == text)
                );
                break;
            }
            assert!(matches!(arrived, Arrived::Part));
            assert!(
                matches!(joiner.take::<String, u8>(&beat_record), Ok(Arrived::Beat(beat)) if beat.value == 7)
            );
        }
    }

    #[test]
    fn nonsense_is_refused_without_a_panic() {
        let mut random = fastrand::Rng::with_seed(1);
        for _ in 0..20_000 {
            let record: Vec<u8> = (0..random.usize(0..40)).map(|_| random.u8(..)).collect();
            let _ = Joiner::default().take::<Told, Option<Told>>(&record);
        }
        // An array said to have 4 billion entries, and one nested without end.
        assert_eq!(decode::<Vec<u64>>(&[0xdd, 0xff, 0xff, 0xff, 0xff]), None);
        assert!(decode::<serde::de::IgnoredAny>(&vec![0x91; 1_000_000]).is_none());
    }

    #[test]
    fn a_message_without_an_end_is_not_kept() {
        let mut joiner = Joiner::default();
        let mut part = vec![b'x'; MAX_RECORD];
        part[0] = PART;
        let ends = (0..2 * MAX_MESSAGE / MAX_RECORD).any(|_| joiner.take::<String, ()>(&part).is_err());
        assert!(ends && joiner.parts.len() <= MAX_MESSAGE);
    }
}
