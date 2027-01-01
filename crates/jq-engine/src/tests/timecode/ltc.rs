//! A receiver of LTC, for tests (also of jq-core, which has this file as a module of its own).

use jq_timecode::Address;

/// A word of LTC that was read: its address, whether it says that addresses are dropped, and where it began and ended.
#[derive(Clone, Copy, Debug)]
pub struct Read {
    pub address: Address,
    pub drops: bool,
    pub from: f64,
    pub to: f64,
}

/// Reads the words in `line`, a bit being about `bit` samples long.
pub fn read(line: &[f32], mut bit: f64) -> Vec<Read> {
    let mut words = Vec::new();
    // The bits since the last gap, with where each began.
    let mut bits: Vec<(bool, f64)> = Vec::new();
    let mut edge = 0.0;
    let mut half: Option<f64> = None;
    // The last sample that is not 0: one alone is that of an edge just there, more are silence.
    let mut last = (usize::MAX - 9, 0.0_f32);
    for (i, &b) in line.iter().enumerate().filter(|(_, sample)| **sample != 0.0) {
        let (before, a) = std::mem::replace(&mut last, (i, b));
        let silent = before + 2 < i || before > i;
        if !silent && a * b > 0.0 {
            continue;
        }
        let at = if silent {
            i as f64 - 0.5
        } else {
            before as f64 + (i - before) as f64 * f64::from(a / (a - b))
        };
        let length = at - edge;
        let from = std::mem::replace(&mut edge, at);
        if silent || length > 1.5 * bit {
            (bits, half) = (Vec::new(), None);
            continue;
        }
        if length > 0.75 * bit {
            half = None;
            bits.push((false, from));
            bit += (length - bit) * 0.1;
        } else if let Some(from) = half.take() {
            bits.push((true, from));
        } else {
            half = Some(from);
            continue;
        }
        let Some(word) = bits.len().checked_sub(80).map(|first| &bits[first..]) else { continue };
        let value = |at: usize, length: usize| {
            (0..length).fold(0, |value, bit| value | u8::from(word[at + bit].0) << bit)
        };
        if value(64, 8) != 0b1111_1100 || value(72, 8) != 0b1011_1111 {
            continue;
        }
        assert_eq!(word.iter().filter(|(one, _)| !one).count() % 2, 0, "an even number of zeros");
        let two = |at| value(at + 8, if at == 0 || at == 48 { 2 } else { 3 }) * 10 + value(at, 4);
        let address = Address::new(two(48), two(32), two(16), two(0)).expect("an address");
        words.push(Read { address, drops: word[10].0, from: word[0].1, to: at });
    }
    words
}
