//! What the timeline draws itself: the columns of peaks, lines, ribbons and fades.

use gpui_kit::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, black, fill, point, px, rgb, size};
use jq_show::Pass;
use jq_show::parts::{Span, level_at};

use super::FILE_LANE;
use crate::theme::{alpha, color};
use crate::waveform::peaks::Tiles;
use crate::waveform::{FadeSegment, Stretch, level_of, parts as part_edit};

/// The content's device pixel at the view's left edge, scrolled by `scroll_left`.
pub(super) fn first_column(scroll_left: f32, scale: f32) -> i64 {
    (f64::from(scroll_left) * f64::from(scale)).round() as i64
}

/// The loudest peak under each of `count` columns from the content's column `first` on, `per_sec` of them a second.
/// Columns are counted from the file's start, so one shows the same wherever the view is scrolled to.
pub(super) fn columns(
    overview: &Stretch,
    tiles: &Tiles,
    level: Option<i32>,
    per_sec: f64,
    first: i64,
    count: usize,
) -> Vec<f32> {
    (first..)
        .take(count)
        .map(|column| {
            let since = column as f64 / per_sec;
            let detail = level.and_then(|level| tiles.at(level, since));
            level_of(detail.unwrap_or(overview), since, (column + 1) as f64 / per_sec) as f32
        })
        .collect()
}

/// The stretches of the file (start, length) the passes of `spans` play between cue times `from` and `to`.
pub(super) fn file_ranges(spans: &[Span], from: f64, to: f64) -> Vec<(f64, f64)> {
    spans
        .iter()
        .filter_map(|span| {
            let (since, until) = (from.max(span.at), to.min(span.end()));
            // Backwards, the later end comes first in the file.
            let first = span.file_at(if span.reversed { until } else { since } - span.at)?;
            (until > since).then_some((first, until - since))
        })
        .take(16)
        .collect()
}

/// [`columns`] of a cue with parts, in cue time: each column from the file's peaks where its pass plays (pieced
/// together from the overview and the detail tiles, as the file's own) at the level it plays at there (`resolved`), in
/// its pass's colour (`colours`, one per pass); nothing where no pass is.
#[allow(clippy::too_many_arguments)]
pub(in crate::waveform) fn cue_columns(
    spans: &[Span],
    resolved: &[Pass],
    colours: &[Hsla],
    overview: &Stretch,
    tiles: &Tiles,
    level: Option<i32>,
    per_sec: f64,
    first: i64,
    count: usize,
) -> Vec<(f32, Option<Hsla>)> {
    let mut pass = 0;
    (first..)
        .take(count)
        .map(|column| {
            let since = column as f64 / per_sec;
            while pass < spans.len() && spans[pass].end() <= since {
                pass += 1;
            }
            let Some(span) = spans.get(pass).filter(|span| span.at <= since) else {
                return (0.0, None);
            };
            let colour = colours.get(pass).copied();
            let until = ((column + 1) as f64 / per_sec).min(span.end());
            let (Some(a), Some(b)) = (span.file_at(since - span.at), span.file_at(until - span.at)) else {
                return (0.0, colour);
            };
            let (file_since, file_until) = (a.min(b), a.max(b));
            let detail = level.and_then(|level| tiles.at(level, file_since));
            let peak = level_of(detail.unwrap_or(overview), file_since, file_until.max(file_since));
            let middle = since + (file_until - file_since) / 2.0;
            let gain = level_at(resolved, middle).map_or(1.0, |db| 10f64.powf(db / 20.0));
            ((peak * gain).min(1.0) as f32, colour)
        })
        .collect()
}

/// The whole file in `count` columns for the file lane: what the parts play in their colours, the rest dim (without
/// parts all of it plays).
pub(super) fn file_columns(
    overview: &Stretch,
    parts: &[jq_show::Part],
    count: usize,
) -> Vec<(f32, Option<Hsla>)> {
    let file = overview.to;
    if count == 0 || file <= 0.0 {
        return Vec::new();
    }
    let per = file / count as f64;
    let ranges: Vec<_> = parts
        .iter()
        .filter_map(|part| part.range(file).map(|range| (range, part_edit::colour(part, 0, file))))
        .collect();
    let rest = if parts.is_empty() { rgb(color::FG_2).into() } else { alpha(color::DIM, 0.6) };
    (0..count)
        .map(|column| {
            let since = column as f64 * per;
            let middle = since + per / 2.0;
            let colour = ranges
                .iter()
                .find(|((from, to), _)| *from <= middle && middle < *to)
                .map_or(rest, |(_, colour)| *colour);
            (level_of(overview, since, since + per) as f32, Some(colour))
        })
        .collect()
}

/// A pass's ribbon: its place on the file lane, its place in the cue (view x), its colour. Of a reversed pass the
/// place on the file lane runs from right to left, so the ribbon is twisted.
pub(super) struct Ribbon {
    pub(super) file: (f32, f32),
    pub(super) cue: (f32, f32),
    pub(super) colour: Hsla,
}

/// A level line: its points (view x, y), how wide and how strong it is drawn.
pub(super) struct LevelLine {
    pub(super) points: Vec<(f32, f32)>,
    pub(super) width: f32,
    pub(super) opacity: f32,
}

/// One column per device pixel in its colour (none: not drawn), mirrored around the middle of the stretch `height` px
/// high from `top` down.
pub(super) fn paint_columns(
    peaks: &[(f32, Option<Hsla>)],
    top: f32,
    height: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if height <= 0.0 {
        return;
    }
    let middle = bounds.origin.y + px(top + height / 2.0);
    let reach = (height / 2.0 - 4.0).max(1.0);
    // From a whole device pixel on, so every column is exactly one wide.
    let left = window.pixel_snap(bounds.origin.x);
    let width = 1.0 / window.scale_factor();
    for (column, &(peak, colour)) in peaks.iter().enumerate() {
        let Some(colour) = colour else { continue };
        let half = (peak * reach).max(0.5);
        let origin = point(left + px(column as f32 * width), middle - px(half));
        window.paint_quad(fill(Bounds::new(origin, size(px(width), px(half * 2.0))), colour));
    }
}

/// The level lines, in the colour of levels.
pub(super) fn paint_lines(lines: &[LevelLine], bounds: Bounds<Pixels>, window: &mut Window) {
    for line in lines {
        let Some(&(x0, y0)) = line.points.first() else { continue };
        let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
        let mut path = PathBuilder::stroke(px(line.width));
        path.move_to(at(x0, y0));
        for &(x, y) in &line.points[1..] {
            path.line_to(at(x, y));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, alpha(color::FADE_SOFT, line.opacity));
        }
    }
}

/// Each pass's ribbon from its place on the file lane down to its place in the cue, at `lane_top`.
pub(super) fn paint_ribbons(ribbons: &[Ribbon], lane_top: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    let (y0, y1) = (bounds.origin.y + px(FILE_LANE), bounds.origin.y + px(lane_top));
    let middle = (y0 + y1) / 2.0;
    let x = |at: f32| bounds.origin.x + px(at);
    for ribbon in ribbons {
        let (file_from, file_to) = (x(ribbon.file.0), x(ribbon.file.1));
        let (cue_from, cue_to) = (x(ribbon.cue.0), x(ribbon.cue.1));
        let mut path = PathBuilder::fill();
        path.move_to(point(file_from, y0));
        path.cubic_bezier_to(point(cue_from, y1), point(file_from, middle), point(cue_from, middle));
        path.line_to(point(cue_to, y1));
        path.cubic_bezier_to(point(file_to, y0), point(cue_to, middle), point(file_to, middle));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, ribbon.colour);
        }
    }
}

/// What a fade takes away is shaded, its curve drawn over it, in the stretch `height` px high from `top` down; `place`
/// gives the view x of a cue time, `pps` px a second.
pub(super) fn paint_fades(
    fades: &[FadeSegment],
    pps: f64,
    place: impl Fn(f64) -> f32,
    top: f32,
    height: f32,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if height <= 0.0 || pps <= 0.0 {
        return;
    }
    let x = |secs: f64| bounds.origin.x + px(place(secs));
    let y = |gain: f64| bounds.origin.y + px(top + (1.0 - gain as f32) * height);
    let top = bounds.origin.y + px(top);
    for fade in fades {
        let steps = (((fade.to - fade.from) * pps / 4.0).ceil() as usize).clamp(8, 400);
        let curve: Vec<_> = (0..=steps)
            .map(|i| {
                let pos = i as f64 / steps as f64;
                point(x(fade.from + pos * (fade.to - fade.from)), y(fade.gain(pos)))
            })
            .collect();
        paint_fade(&curve, top, window);
    }
}

/// A fade's `curve`, the stretch between it and `top` shaded.
pub fn paint_fade(curve: &[Point<Pixels>], top: Pixels, window: &mut Window) {
    let (Some(first), Some(last)) = (curve.first(), curve.last()) else {
        return;
    };
    let mut area = PathBuilder::fill();
    area.move_to(point(first.x, top));
    for &at in curve {
        area.line_to(at);
    }
    area.line_to(point(last.x, top));
    area.close();
    if let Ok(path) = area.build() {
        window.paint_path(path, black().opacity(0.45));
    }
    let mut line = PathBuilder::stroke(px(1.5));
    line.move_to(*first);
    for &at in &curve[1..] {
        line.line_to(at);
    }
    if let Ok(path) = line.build() {
        window.paint_path(path, rgb(color::FADE));
    }
}

/// Width of a trigger's triangle, as a share of its height.
pub const TRIANGLE: f32 = 0.87;

/// A mark's handle: a square `side` px wide in `primary`, turned 45°, in the middle of its box.
pub fn paint_diamond(bounds: Bounds<Pixels>, side: f32, window: &mut Window) {
    paint_diamond_in(bounds, side, color::PRIMARY, window);
}

/// A trigger's handle: a triangle pointing right, `side` px high, in `colour`, whose left side stands `left` px into its box
/// and in the middle of its height; `backwards` all of it the other way round, from the right side of its box.
pub fn paint_triangle(
    bounds: Bounds<Pixels>,
    left: f32,
    side: f32,
    colour: u32,
    backwards: bool,
    window: &mut Window,
) {
    let middle = bounds.center().y;
    let (left, tip) = if backwards {
        (bounds.right() - px(left), -side * TRIANGLE)
    } else {
        (bounds.origin.x + px(left), side * TRIANGLE)
    };
    let mut path = PathBuilder::fill();
    path.move_to(point(left, middle - px(side / 2.0)));
    path.line_to(point(left + px(tip), middle));
    path.line_to(point(left, middle + px(side / 2.0)));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(colour));
    }
}

/// [`paint_diamond`] in `colour`.
pub(super) fn paint_diamond_in(bounds: Bounds<Pixels>, side: f32, colour: u32, window: &mut Window) {
    let middle = bounds.center();
    let reach = px(side * std::f32::consts::FRAC_1_SQRT_2);
    let mut path = PathBuilder::fill();
    path.move_to(point(middle.x, middle.y - reach));
    path.line_to(point(middle.x + reach, middle.y));
    path.line_to(point(middle.x, middle.y + reach));
    path.line_to(point(middle.x - reach, middle.y));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, rgb(colour));
    }
}
