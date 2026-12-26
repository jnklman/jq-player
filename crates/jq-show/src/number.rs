//! Cue numbers for newly inserted cues.

use std::collections::HashSet;

use crate::model::{Cue, CueKind, Numbering};

/// Numbers for `count` cues inserted at `at` into `list`, whose numbers are
/// `prefix` followed by a number (`""` in the main list, `"7."` in group 7),
/// read as `numbering` says. n and m are the nearest numbered cues around
/// `at` (nothing before the first, no m at the end).
///
/// [`Numbering::Decimal`]: between n and m the cues get n+1, n+2, … (next
/// whole numbers) if they fit below m, otherwise evenly spaced decimals: one
/// cue between 2 and 3 gets 2.5, two get 2.3 and 2.7.
///
/// [`Numbering::Parts`]: each part of a number counts on its own (1.9 < 1.10
/// < 2, and 1 < 1.1). The cues count on from n at the shallowest part where
/// they all fit below m: after 1.5 and before 4 they get 2, 3; between 2 and
/// 3, 2.1, 2.2; between 1.9 and 1.10, 1.9.1.
///
/// Numbers in `taken` are avoided; if nothing fits, the cues get the largest
/// whole number (first part) in the list + 1, + 2, …
pub fn new_numbers(
    list: &[Cue],
    prefix: &str,
    at: usize,
    count: usize,
    taken: &HashSet<&str>,
    numbering: Numbering,
) -> Vec<String> {
    let at = at.min(list.len());
    let numbers = match numbering {
        Numbering::Decimal => {
            let (prev, next) = around(list, prefix, at, decimal::parse);
            decimal::between(prev.unwrap_or((0.0, 0)), next, count)
        }
        Numbering::Parts => {
            let (prev, next) = around(list, prefix, at, parts::parse);
            parts::between(&prev.unwrap_or_default(), next.as_deref(), count)
        }
    };
    let numbers = numbers.map(|v| v.into_iter().map(|n| format!("{prefix}{n}")).collect::<Vec<_>>());
    if let Some(numbers) = numbers
        && numbers.iter().all(|n| !taken.contains(n.as_str()))
    {
        return numbers;
    }
    let whole = |c: &Cue| {
        let number = c.number.strip_prefix(prefix)?;
        let valid = match numbering {
            Numbering::Decimal => decimal::parse(number).is_some(),
            Numbering::Parts => parts::parse(number).is_some(),
        };
        if valid { number.split('.').next()?.parse::<u64>().ok() } else { None }
    };
    let max = list.iter().filter_map(whole).max().unwrap_or(0).min(u64::MAX / 2);
    (max + 1..).map(|n| format!("{prefix}{n}")).filter(|n| !taken.contains(n.as_str())).take(count).collect()
}

/// Numbers what is inside a copied group after the group's own new number:
/// the cues that have a number get 3.1, 3.2, … in group 3 (nested 3.1.1), or,
/// in a group without one, the next numbers for `at` in `list`, where the copy
/// is inserted. Numbers in `taken` are avoided, and the new ones added to it.
/// Nothing happens to a cue that is no group.
pub fn number_inside(
    cue: &mut Cue,
    list: &[Cue],
    at: usize,
    taken: &mut HashSet<String>,
    numbering: Numbering,
) {
    let prefix = cue.number_prefix();
    let CueKind::Group(group) = &mut cue.kind else { return };
    let numbered = || |c: &&mut Cue| !c.number.is_empty();
    let count = group.cues.iter_mut().filter(numbered()).count();
    if count > 0 {
        let used = taken.iter().map(String::as_str).collect();
        let numbers = if cue.number.is_empty() {
            new_numbers(list, "", at, count, &used, numbering)
        } else {
            new_numbers(&[], &prefix, 0, count, &used, numbering)
        };
        for (c, number) in group.cues.iter_mut().filter(numbered()).zip(numbers) {
            taken.insert(number.clone());
            c.number = number;
        }
    }
    for c in &mut group.cues {
        number_inside(c, list, at, taken, numbering);
    }
}

/// The numbers (read by `parse`) of the nearest numbered cues before and
/// from `at`.
fn around<T>(list: &[Cue], prefix: &str, at: usize, parse: fn(&str) -> Option<T>) -> (Option<T>, Option<T>) {
    let value = |c: &Cue| c.number.strip_prefix(prefix).and_then(parse);
    (list[..at].iter().rev().find_map(value), list[at..].iter().find_map(value))
}

mod decimal {
    /// `count` ascending numbers strictly between `prev` and `next` (values
    /// with their number of decimals), or `None` if `next` is not above `prev`.
    pub(super) fn between(
        prev: (f64, usize),
        next: Option<(f64, usize)>,
        count: usize,
    ) -> Option<Vec<String>> {
        let (n, n_decimals) = prev;
        let whole = n.floor() + 1.0;
        let Some((m, m_decimals)) = next else {
            return Some((0..count).map(|i| format(whole + i as f64, 0)).collect());
        };
        if m <= n {
            return None;
        }
        if whole + count as f64 - 1.0 < m {
            return Some((0..count).map(|i| format(whole + i as f64, 0)).collect());
        }
        // Fewest decimals (at least one more than n and m have) that keep the
        // evenly spaced values distinct and between n and m.
        for decimals in n_decimals.max(m_decimals) + 1..=9 {
            let scale = 10f64.powi(decimals as i32);
            let values: Vec<f64> = (1..=count)
                .map(|i| n + (m - n) * i as f64 / (count + 1) as f64)
                .map(|v| (v * scale).round() / scale)
                .collect();
            let ascending = values.windows(2).all(|w| w[0] < w[1]);
            if ascending && values.first().is_some_and(|&v| v > n) && values.last().is_some_and(|&v| v < m) {
                return Some(values.into_iter().map(|v| format(v, decimals)).collect());
            }
        }
        None
    }

    /// From here on an `f64` cannot count on by one and still take decimals.
    const TOO_LARGE: f64 = 1e15;

    /// Parses `12` or `12.5` into the value and its number of decimals; `None` also for a number too large to count on.
    pub(super) fn parse(s: &str) -> Option<(f64, usize)> {
        let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
        let digits = |p: &str| p.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || !digits(whole) || !digits(fraction) || s.ends_with('.') {
            return None;
        }
        let value = s.parse().ok().filter(|value| *value < TOO_LARGE)?;
        Some((value, fraction.len()))
    }

    /// `value` with up to `decimals` decimals, without trailing zeros.
    fn format(value: f64, decimals: usize) -> String {
        let s = format!("{value:.decimals$}");
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
    }
}

mod parts {
    /// `count` ascending numbers after `prev` (empty: before every number)
    /// and below `next`, counting on at the shallowest part that leaves room
    /// for all of them; `None` if there is none (`next` not above `prev`, say).
    pub(super) fn between(prev: &[u64], next: Option<&[u64]>, count: usize) -> Option<Vec<String>> {
        let deepest = prev.len().max(next.map_or(0, <[u64]>::len)) + 1;
        (1..=deepest).find_map(|depth| {
            // `prev` cut or padded with zeros to `depth` parts, its last counted on.
            let mut base: Vec<u64> = (0..depth).map(|i| prev.get(i).copied().unwrap_or(0)).collect();
            let last = base.pop()?;
            let numbers = (1..=count as u64)
                .map(|i| {
                    let part = last.checked_add(i)?;
                    Some(base.iter().copied().chain([part]).collect::<Vec<_>>())
                })
                .collect::<Option<Vec<_>>>()?;
            let fits = match (next, numbers.last()) {
                (Some(next), Some(highest)) => highest.as_slice() < next,
                _ => true,
            };
            fits.then(|| numbers.iter().map(|n| format(n)).collect())
        })
    }

    /// Parses `12`, `12.5` or `1.10.2` into its parts.
    pub(super) fn parse(s: &str) -> Option<Vec<u64>> {
        s.split('.')
            .map(|part| if part.bytes().all(|b| b.is_ascii_digit()) { part.parse().ok() } else { None })
            .collect()
    }

    fn format(parts: &[u64]) -> String {
        parts.iter().map(u64::to_string).collect::<Vec<_>>().join(".")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CueKind, WaitCue};

    fn list(numbers: &[&str]) -> Vec<Cue> {
        numbers
            .iter()
            .map(|n| {
                let mut c = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
                c.number = (*n).into();
                c
            })
            .collect()
    }

    fn numbers_by(numbering: Numbering, existing: &[&str], at: usize, count: usize) -> Vec<String> {
        let cues = list(existing);
        let taken = cues.iter().map(|c| c.number.as_str()).collect();
        new_numbers(&cues, "", at, count, &taken, numbering)
    }

    fn decimal(existing: &[&str], at: usize, count: usize) -> Vec<String> {
        numbers_by(Numbering::Decimal, existing, at, count)
    }

    fn parts(existing: &[&str], at: usize, count: usize) -> Vec<String> {
        numbers_by(Numbering::Parts, existing, at, count)
    }

    #[test]
    fn whole_number_if_there_is_room() {
        for numbers in [decimal, parts] {
            assert_eq!(numbers(&["1", "5"], 1, 1), ["2"]);
            assert_eq!(numbers(&["1", "5"], 1, 3), ["2", "3", "4"]);
            assert_eq!(numbers(&["1", "2"], 2, 2), ["3", "4"], "at the end");
            assert_eq!(numbers(&[], 0, 2), ["1", "2"]);
            assert_eq!(numbers(&["2.5", "5"], 1, 1), ["3"], "next whole number after a decimal");
        }
    }

    #[test]
    fn decimal_halves_the_gap_if_no_whole_number_fits() {
        assert_eq!(decimal(&["2", "3"], 1, 1), ["2.5"]);
        assert_eq!(decimal(&["2.5", "3"], 1, 1), ["2.75"]);
        assert_eq!(decimal(&["2", "2.1"], 1, 1), ["2.05"]);
        assert_eq!(decimal(&["1"], 0, 1), ["0.5"], "at the start");
    }

    #[test]
    fn decimal_cues_share_the_gap() {
        assert_eq!(decimal(&["2", "3"], 1, 2), ["2.3", "2.7"]);
        assert_eq!(decimal(&["2", "3"], 1, 3), ["2.3", "2.5", "2.8"]);
        assert_eq!(decimal(&["1", "3"], 1, 3), ["1.5", "2", "2.5"], "two whole numbers are not enough");
        assert_eq!(decimal(&["2", "2.1"], 1, 2), ["2.03", "2.07"]);
    }

    #[test]
    fn numbers_too_large_to_count_on_are_left_out() {
        let longest = "9".repeat(400);
        for number in ["99999999999999999999", "9007199254740992", &longest] {
            assert_eq!(decimal(&["3", number], 2, 2), ["4", "5"], "after {number}");
            assert_eq!(decimal(&["3", number], 1, 2), ["4", "5"], "before {number}");
        }
    }

    #[test]
    fn decimal_reads_1_10_as_1_1() {
        assert_eq!(decimal(&["1.05", "1.10"], 1, 1), ["1.075"]);
        assert_eq!(decimal(&["1.9", "1.10"], 1, 1), ["2"], "out of order: after the largest");
    }

    #[test]
    fn parts_count_on_a_part_deeper_if_no_whole_number_fits() {
        assert_eq!(parts(&["2", "3"], 1, 1), ["2.1"]);
        assert_eq!(parts(&["2.1", "3"], 1, 1), ["2.2"]);
        assert_eq!(parts(&["2", "3"], 1, 3), ["2.1", "2.2", "2.3"]);
        assert_eq!(parts(&["1", "3"], 1, 3), ["1.1", "1.2", "1.3"], "two whole numbers are not enough");
        assert_eq!(parts(&["2.1", "2.2"], 1, 1), ["2.1.1"]);
        assert_eq!(parts(&["2", "2.1"], 1, 1), ["2.0.1"]);
        assert_eq!(parts(&["1"], 0, 1), ["0.1"], "at the start");
        assert_eq!(parts(&["1.9.3", "1.12"], 1, 2), ["1.10", "1.11"], "counts on at the second part");
    }

    #[test]
    fn parts_count_on_their_own() {
        assert_eq!(parts(&["1.9", "1.10"], 1, 1), ["1.9.1"], "1.10 comes after 1.9");
        assert_eq!(parts(&["1.10", "2"], 1, 1), ["1.11"]);
        assert_eq!(parts(&["1.1", "1.10"], 1, 2), ["1.2", "1.3"]);
        assert_eq!(parts(&["1.10", "1.9"], 1, 1), ["2"], "out of order");
        assert_eq!(parts(&["2", "2.0"], 1, 1), ["3"], "nothing between");
        assert_eq!(parts(&["18446744073709551615"], 1, 1), ["18446744073709551615.1"], "no room in the part");
    }

    #[test]
    fn skips_cues_without_a_number() {
        assert_eq!(decimal(&["2", "", "Pause", "1.", "3"], 4, 1), ["2.5"]);
        assert_eq!(parts(&["2", "", "Pause", "1.", "3"], 4, 1), ["2.1"]);
        assert_eq!(decimal(&["2", "1.2.3", "3"], 2, 1), ["2.5"], "not a decimal");
    }

    #[test]
    fn falls_back_to_the_end_if_out_of_order() {
        for numbers in [decimal, parts] {
            assert_eq!(numbers(&["5", "3"], 1, 1), ["6"]);
            assert_eq!(numbers(&["1", "3", "2"], 1, 1), ["4"], "2 is taken");
        }
    }

    #[test]
    fn group_numbers_keep_the_prefix() {
        let cues = list(&["7.1", "7.2"]);
        let taken = HashSet::new();
        assert_eq!(new_numbers(&cues, "7.", 1, 1, &taken, Numbering::Decimal), ["7.1.5"]);
        assert_eq!(new_numbers(&cues, "7.", 1, 1, &taken, Numbering::Parts), ["7.1.1"]);
        assert_eq!(new_numbers(&cues, "7.", 2, 1, &taken, Numbering::Parts), ["7.3"]);
        let cues = list(&["7.9", "7.10"]);
        assert_eq!(new_numbers(&cues, "7.", 1, 1, &taken, Numbering::Parts), ["7.9.1"]);
    }
}
