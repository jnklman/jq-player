//! A cue's detail text with its simple formatting, as `app/src/lib/richText.ts` reads it: plain text with
//! Markdown-like markers, `**bold**`, `*italic*`, `__underlined__`, `~~struck~~`. Markers pair up only within a line;
//! an unpaired one stays literal text. The playhead cue shows the text formatted ([`highlights`]), the cue list
//! without its markers ([`plain_text`]), the detail text's editor with faint markers ([`editor_highlights`]), whose
//! formatting buttons switch a format with [`toggle_format`].

use std::ops::Range;

use gpui_kit::{FontStyle, FontWeight, HighlightStyle, StrikethroughStyle, UnderlineStyle, px};

/// A format and its marker, in the order the parser tries them (longest first per character).
const ORDER: [(Format, &str); 4] =
    [(Format::Bold, "**"), (Format::Underline, "__"), (Format::Strike, "~~"), (Format::Italic, "*")];

/// A format of the detail text (`Format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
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

/// A piece of the text in one style at byte `from` of the whole text (`Piece`); `marker` for the markers themselves,
/// in the styles around them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub from: usize,
    pub styles: Styles,
    pub marker: bool,
}

/// The pieces of `line` (`parseLine`), inside the formats `styles`; `bytes[i]` is where its character `i` starts in
/// the whole text (one entry more, for its end).
fn parse_line(line: &[char], bytes: &[usize], styles: Styles, out: &mut Vec<Piece>) {
    let mut plain_from = 0;
    let mut index = 0;
    let piece = |from: usize, to: usize, marker: bool| Piece {
        text: line[from..to].iter().collect(),
        from: bytes[from],
        styles,
        marker,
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
                if index > plain_from {
                    out.push(piece(plain_from, index, false));
                }
                out.push(piece(index, from, true));
                parse_line(&line[from..close], &bytes[from..=close], styles.with(*format), out);
                index = close + marker.len();
                out.push(piece(close, index, true));
                plain_from = index;
                continue;
            }
        }
        index += 1;
    }
    if line.len() > plain_from {
        out.push(piece(plain_from, line.len(), false));
    }
}

/// Every piece of the text, markers included; line breaks are pieces of their own (`parsePieces`).
pub fn pieces(text: &str) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut offset = 0;
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(Piece {
                text: "\n".to_owned(),
                from: offset - 1,
                styles: Styles::default(),
                marker: false,
            });
        }
        let chars: Vec<char> = line.chars().collect();
        let mut bytes: Vec<usize> = line.char_indices().map(|(at, _)| offset + at).collect();
        bytes.push(offset + line.len());
        parse_line(&chars, &bytes, Styles::default(), &mut out);
        offset += line.len() + 1;
    }
    out
}

/// The text in segments of one style each, without the markers; line breaks stay in the text, as segments of their
/// own (`parseRichText`).
pub fn parse(text: &str) -> Vec<Segment> {
    pieces(text)
        .into_iter()
        .filter(|piece| !piece.marker)
        .map(|piece| Segment { text: piece.text, styles: piece.styles })
        .collect()
}

/// How a piece's styles are drawn (`pieceClass`: `font-bold`, `italic`, `underline`, `line-through`; a marker
/// `opacity-40`); `None` for plain text.
fn style_of(styles: Styles, marker: bool) -> Option<HighlightStyle> {
    if styles.plain() && !marker {
        return None;
    }
    Some(HighlightStyle {
        font_weight: styles.bold.then_some(FontWeight::BOLD),
        font_style: styles.italic.then_some(FontStyle::Italic),
        underline: styles.underline.then(|| UnderlineStyle { thickness: px(1.0), ..Default::default() }),
        strikethrough: styles.strike.then(|| StrikethroughStyle { thickness: px(1.0), ..Default::default() }),
        fade_out: marker.then_some(0.6),
        ..Default::default()
    })
}

/// The styles of the text as the editor shows it (markers kept, faint), by byte ranges of `text`.
pub fn editor_highlights(text: &str) -> Vec<(Range<usize>, HighlightStyle)> {
    pieces(text)
        .into_iter()
        .filter_map(|piece| {
            let style = style_of(piece.styles, piece.marker)?;
            Some((piece.from..piece.from + piece.text.len(), style))
        })
        .collect()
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
        if let Some(style) = style_of(segment.styles, false) {
            styled.push((start..plain.len(), style));
        }
    }
    (plain, styled)
}

/// A text change: `text` replaces the bytes `from..to`, then `start..end` is selected (in the new text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChange {
    pub from: usize,
    pub to: usize,
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// How many `mark` bytes run right before byte `at` of `text`.
fn run_before(text: &str, at: usize, mark: u8) -> usize {
    text.as_bytes()[..at].iter().rev().take_while(|&&other| other == mark).count()
}

/// How many `mark` bytes run from byte `at` of `text`.
fn run_from(text: &str, at: usize, mark: u8) -> usize {
    text.as_bytes()[at..].iter().take_while(|&&other| other == mark).count()
}

/// Whether a run of `count` marker characters holds `marker` (`***` holds both `**` and `*`).
fn holds_str(marker: &str, count: usize) -> bool {
    count == marker.len() || (marker.starts_with('*') && count == 3)
}

/// Switches `format` for the selection `start..end` (bytes) of `value` (`toggleFormat`): removes the markers around
/// or at the edges of the selection, or else puts them around it (per line, without the spaces at its ends). An
/// empty selection gets a pair of markers with the caret between them.
pub fn toggle_format(value: &str, start: usize, end: usize, format: Format) -> TextChange {
    let marker = ORDER.iter().find(|(other, _)| *other == format).map_or("*", |(_, marker)| marker);
    let size = marker.len();
    let mark = marker.as_bytes()[0];
    let selected = &value[start..end];

    // Markers just outside the selection.
    if holds_str(marker, run_before(value, start, mark)) && holds_str(marker, run_from(value, end, mark)) {
        return TextChange {
            from: start - size,
            to: end + size,
            text: selected.to_owned(),
            start: start - size,
            end: end - size,
        };
    }
    // Markers at the edges of the selection.
    if selected.len() > 2 * size
        && holds_str(marker, run_from(selected, 0, mark))
        && holds_str(marker, run_before(selected, selected.len(), mark))
    {
        let inner = &selected[size..selected.len() - size];
        return TextChange { from: start, to: end, text: inner.to_owned(), start, end: start + inner.len() };
    }
    if start == end {
        return TextChange {
            from: start,
            to: end,
            text: format!("{marker}{marker}"),
            start: start + size,
            end: start + size,
        };
    }
    let wrapped = selected
        .split('\n')
        .map(|line| {
            let body = line.trim_start();
            let lead = &line[..line.len() - body.len()];
            let body_end = body.trim_end();
            let trail = &body[body_end.len()..];
            if body_end.is_empty() {
                line.to_owned()
            } else {
                format!("{lead}{marker}{body_end}{marker}{trail}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let length = wrapped.len();
    TextChange { from: start, to: end, text: wrapped, start, end: start + length }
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

    #[test]
    fn pieces_keep_the_markers_at_their_bytes() {
        let found = pieces("ä **b**\nc");
        let shown: Vec<(&str, usize, bool)> =
            found.iter().map(|piece| (piece.text.as_str(), piece.from, piece.marker)).collect();
        assert_eq!(
            shown,
            [
                ("ä ", 0, false),
                ("**", 3, true),
                ("b", 5, false),
                ("**", 6, true),
                ("\n", 8, false),
                ("c", 9, false)
            ]
        );
        assert!(found[2].styles.bold && !found[1].styles.bold, "a marker is in the styles around it");
        let styled = editor_highlights("ä **b**");
        assert_eq!(styled.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>(), [3..5, 5..6, 6..8]);
        assert_eq!(styled[0].1.fade_out, Some(0.6));
        assert_eq!(styled[1].1.font_weight, Some(FontWeight::BOLD));
    }

    fn toggled(value: &str, start: usize, end: usize, format: Format) -> (String, String) {
        let change = toggle_format(value, start, end, format);
        let text = format!("{}{}{}", &value[..change.from], change.text, &value[change.to..]);
        let selected = text[change.start..change.end].to_owned();
        (text, selected)
    }

    #[test]
    fn toggling_a_format_wraps_or_unwraps_the_selection() {
        assert_eq!(toggled("a word b", 2, 6, Format::Bold), ("a **word** b".into(), "**word**".into()));
        // Markers just outside the selection, or at its edges, go.
        assert_eq!(toggled("a **word** b", 4, 8, Format::Bold), ("a word b".into(), "word".into()));
        assert_eq!(toggled("a **word** b", 2, 10, Format::Bold), ("a word b".into(), "word".into()));
        // Per line, without the spaces at its ends; an empty line stays as it is.
        assert_eq!(toggled(" one \n\ntwo", 0, 10, Format::Strike).0, " ~~one~~ \n\n~~two~~");
        // An empty selection gets a pair with the caret between.
        let change = toggle_format("ab", 1, 1, Format::Underline);
        assert_eq!((change.text.as_str(), change.start, change.end), ("____", 3, 3));
        // `***` holds both bold and italic.
        assert_eq!(toggled("***x***", 3, 4, Format::Italic).0, "**x**");
        assert_eq!(toggled("ü x", 3, 4, Format::Italic).0, "ü *x*");
    }
}
