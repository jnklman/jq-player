//! A cue's detail text with its simple formatting, as `app/src/lib/richText.ts` reads it: plain text with
//! Markdown-like markers, `**bold**`, `*italic*`, `__underlined__`, `~~struck~~`. Markers pair up only within a line;
//! an unpaired one stays literal text. The playhead cue shows the text formatted ([`highlights`]), the cue list
//! without its markers ([`plain_text`]).

use std::ops::Range;

use gpui_kit::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle, px};

/// A format and its marker, in the order the parser tries them (longest first per character).
const ORDER: [(Format, &str); 4] =
    [(Format::Bold, "**"), (Format::Underline, "__"), (Format::Strike, "~~"), (Format::Italic, "*")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Format {
    Bold,
    Italic,
    Underline,
    Strike,
}

/// The formats a piece of text is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Styles {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

impl Styles {
    fn has(self, format: Format) -> bool {
        match format {
            Format::Bold => self.bold,
            Format::Italic => self.italic,
            Format::Underline => self.underline,
            Format::Strike => self.strike,
        }
    }

    fn with(mut self, format: Format) -> Self {
        match format {
            Format::Bold => self.bold = true,
            Format::Italic => self.italic = true,
            Format::Underline => self.underline = true,
            Format::Strike => self.strike = true,
        }
        self
    }

    fn plain(self) -> bool {
        self == Styles::default()
    }
}

/// A piece of the text in one style, without its markers (`Segment`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub styles: Styles,
}

/// Whether a run of `count` marker characters holds `marker` (`***` holds both `**` and `*`).
fn holds(marker: &[char], count: usize) -> bool {
    count == marker.len() || (marker[0] == '*' && count == 3)
}

fn run_after(line: &[char], at: usize, mark: char) -> usize {
    line[at..].iter().take_while(|&&other| other == mark).count()
}

/// Where the `marker` opened before `from` closes in `line`. Runs of the marker character count as a whole: `**`
/// inside `*…*` does not close it, and `***` closes both `**` and `*`.
fn closing(line: &[char], from: usize, marker: &[char]) -> Option<usize> {
    let mark = marker[0];
    let mut at = from + 1;
    while at < line.len() {
        if line[at] != mark || line[at - 1] == mark {
            at += 1;
            continue;
        }
        let count = run_after(line, at, mark);
        if holds(marker, count) {
            return Some(at + count - marker.len());
        }
        at += count;
    }
    None
}

/// The segments of `line` (`parseLine`), inside the formats `styles`.
fn parse_line(line: &[char], styles: Styles, out: &mut Vec<Segment>) {
    let mut plain_from = 0;
    let mut index = 0;
    let flush = |from: usize, to: usize, out: &mut Vec<Segment>| {
        if to > from {
            out.push(Segment { text: line[from..to].iter().collect(), styles });
        }
    };
    while index < line.len() {
        let found = ORDER.iter().find(|(format, marker)| {
            let marker: Vec<char> = marker.chars().collect();
            !styles.has(*format) && line[index..].starts_with(&marker)
        });
        if let Some((format, marker)) = found {
            let marker: Vec<char> = marker.chars().collect();
            let from = index + marker.len();
            if let Some(close) = closing(line, from, &marker) {
                flush(plain_from, index, out);
                parse_line(&line[from..close], styles.with(*format), out);
                index = close + marker.len();
                plain_from = index;
                continue;
            }
        }
        index += 1;
    }
    flush(plain_from, line.len(), out);
}

/// The text in segments of one style each, without the markers; line breaks stay in the text, as segments of their
/// own (`parseRichText`).
pub fn parse(text: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(Segment { text: "\n".to_owned(), styles: Styles::default() });
        }
        let chars: Vec<char> = line.chars().collect();
        parse_line(&chars, Styles::default(), &mut out);
    }
    out
}

/// The text without its markers (`plainText`), for one-line previews.
pub fn plain_text(text: &str) -> String {
    parse(text).into_iter().map(|segment| segment.text).collect()
}

/// The text without its markers and the styles of its formatted ranges (byte offsets), for a `StyledText`
/// (`pieceClass`: `font-bold`, `italic`, `underline`, `line-through`).
pub fn highlights(text: &str) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut plain = String::new();
    let mut styled = Vec::new();
    for segment in parse(text) {
        let start = plain.len();
        plain.push_str(&segment.text);
        let styles = segment.styles;
        if styles.plain() {
            continue;
        }
        let style = HighlightStyle {
            font_weight: styles.bold.then_some(FontWeight::BOLD),
            font_style: styles.italic.then_some(FontStyle::Italic),
            underline: styles.underline.then(|| UnderlineStyle { thickness: px(1.0), ..Default::default() }),
            strikethrough: styles
                .strike
                .then(|| StrikethroughStyle { thickness: px(1.0), ..Default::default() }),
            ..Default::default()
        };
        styled.push((start..plain.len(), style));
    }
    (plain, styled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Styles {
        Styles { bold: true, ..Styles::default() }
    }

    fn italic() -> Styles {
        Styles { italic: true, ..Styles::default() }
    }

    fn segment(text: &str, styles: Styles) -> Segment {
        Segment { text: text.to_owned(), styles }
    }

    #[test]
    fn markers_pair_up_within_a_line() {
        assert_eq!(
            parse("a **b** *c*"),
            [
                segment("a ", Styles::default()),
                segment("b", bold()),
                segment(" ", Styles::default()),
                segment("c", italic())
            ]
        );
        assert_eq!(
            parse("**open\nclose**"),
            [
                segment("**open", Styles::default()),
                segment("\n", Styles::default()),
                segment("close**", Styles::default())
            ]
        );
        assert_eq!(
            parse("***both***"),
            [segment("both", Styles { bold: true, italic: true, ..Styles::default() })]
        );
        assert_eq!(
            parse("__u ~~s~~__"),
            [
                segment("u ", Styles { underline: true, ..Styles::default() }),
                segment("s", Styles { underline: true, strike: true, ..Styles::default() })
            ]
        );
        // `**` inside `*…*` does not close it.
        assert_eq!(plain_text("*a **b** c*"), "a b c");
    }

    #[test]
    fn plain_text_drops_paired_markers_only() {
        assert_eq!(plain_text("**Bold** and *italic*, __under__ ~~gone~~"), "Bold and italic, under gone");
        assert_eq!(plain_text("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(plain_text("***both***"), "both");
        assert_eq!(plain_text("one\ntwo"), "one\ntwo");
    }

    #[test]
    fn highlights_cover_the_formatted_ranges() {
        let (plain, styled) = highlights("ä **fett** _x_\n*kursiv*");
        assert_eq!(plain, "ä fett _x_\nkursiv");
        assert_eq!(styled.len(), 2);
        assert_eq!(&plain[styled[0].0.clone()], "fett");
        assert_eq!(styled[0].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(&plain[styled[1].0.clone()], "kursiv");
        assert_eq!(styled[1].1.font_style, Some(FontStyle::Italic));
    }
}
