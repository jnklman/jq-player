//! Text whose numbers are in the monospaced font, so it does not move while they count.

use std::ops::Range;

use gpui_kit::{HighlightStyle, SharedString, StyledText};

use crate::theme::font;

/// `text` in the font around it, its numbers monospaced.
pub fn numbers(text: impl Into<SharedString>) -> StyledText {
    let text = text.into();
    let ranges = number_ranges(&text);
    // The family only changes for whole runs; the highlights, though empty, split the text into them.
    let runs: Vec<_> = ranges.iter().map(|range| (range.clone(), HighlightStyle::default())).collect();
    StyledText::new(text)
        .with_highlights(runs)
        .with_font_family_overrides(ranges.into_iter().map(|range| (range, font::MONO.into())))
}

/// The numbers in `text` as byte ranges, with their sign and what joins their digits: "1:05", "\u{2212}2,5", "2/∞".
fn number_ranges(text: &str) -> Vec<Range<usize>> {
    let digit = |c: char| c.is_ascii_digit() || c == '∞';
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let before_digit = chars.peek().is_some_and(|&(_, next)| digit(next));
        let in_number = ranges.last().is_some_and(|last| last.end == at);
        let sign = matches!(c, '+' | '-' | '\u{2212}' | '×');
        let joins = in_number && matches!(c, '.' | ',' | ':' | '/');
        if !(digit(c) || before_digit && (sign || joins)) {
            continue;
        }
        let end = at + c.len_utf8();
        match ranges.last_mut() {
            Some(last) if in_number => last.end = end,
            _ => ranges.push(at..end),
        }
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_numbers_with_their_signs_and_separators() {
        let found = |text: &'static str| -> Vec<&str> {
            number_ranges(text).into_iter().map(|range| &text[range]).collect()
        };
        assert_eq!(found("Folgt in 4,0 s"), ["4,0"]);
        assert_eq!(found("Follows in 1:05"), ["1:05"]);
        assert_eq!(found("Vamp 1 · 4/∞"), ["1", "4/∞"]);
        assert_eq!(found("80 % · +3 st"), ["80", "+3"]);
        assert_eq!(found("×2, \u{2212}1.5."), ["×2", "\u{2212}1.5"]);
        assert_eq!(found("Fading out"), [""; 0]);
    }
}
