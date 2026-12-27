//! The key two paired machines share, and the short code it is agreed on with.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Stored on both machines (as hex digits). Who has it may start cues and write files.
#[derive(Clone, PartialEq, Eq)]
pub struct Key(pub(crate) [u8; 32]);

impl Key {
    pub(crate) fn random() -> Self {
        Self(random())
    }
}

/// Never shows the key itself, as this ends up in logs.
impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key")
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let digits: String = self.0.iter().map(|byte| format!("{byte:02x}")).collect();
        serializer.serialize_str(&digits)
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let wrong = || de::Error::custom("a key is 64 hex digits");
        let digits: Option<Vec<u32>> = text.chars().map(|digit| digit.to_digit(16)).collect();
        let digits = digits.filter(|digits| digits.len() == 64).ok_or_else(wrong)?;
        let mut key = [0; 32];
        for (byte, pair) in key.iter_mut().zip(digits.as_chunks().0) {
            let [high, low] = pair;
            *byte = (high * 16 + low) as u8;
        }
        Ok(Self(key))
    }
}

/// Bytes from the system's randomness, without which there is nothing safe to go on with.
pub(crate) fn random<const LENGTH: usize>() -> [u8; LENGTH] {
    let mut bytes = [0; LENGTH];
    getrandom::fill(&mut bytes).expect("system randomness");
    bytes
}

/// How many wrong codes void the right one.
pub(crate) const ATTEMPTS: u32 = 3;
const DIGITS: usize = 6;

/// The code the listening side shows, good for one pairing.
#[derive(Clone, Debug)]
pub(crate) struct Code {
    pub digits: String,
    pub left: u32,
}

impl Code {
    pub fn random() -> Self {
        let limit = 10u64.pow(DIGITS as u32);
        // (Of 64 bits, the share by which some codes are likelier is of no account.)
        let number = u64::from_le_bytes(random()) % limit;
        Self { digits: format!("{number:0DIGITS$}"), left: ATTEMPTS }
    }
}

/// A code as it was typed, without what is only there to group it.
pub(crate) fn typed_code(text: &str) -> String {
    text.chars().filter(|digit| digit.is_alphanumeric()).take(32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{decode, encode};

    #[test]
    fn a_key_is_stored_as_digits_and_never_logged() {
        let key = Key::random();
        assert!(decode::<Key>(&encode(&key).unwrap()) == Some(key.clone()));
        assert_eq!(format!("{key:?}"), "Key");
        for wrong in ["", "ab", &"g".repeat(64), &"ü".repeat(32), &"a".repeat(65)] {
            assert_eq!(decode::<Key>(&encode(&wrong).unwrap()), None);
        }
    }
}
