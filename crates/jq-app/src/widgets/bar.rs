//! A bar filled from the left (a 6 px track in `line` with round ends, or a level meter's 4 px one), with marks over
//! the fill (vamp regions).
//!
//! The fill and the marks are cut to the track's rounded ends. GPUI clips to rectangles only, and the background behind
//! a bar changes with its row (running, paused, hover, selection), so the corners can't be painted over as the panel
//! frame does. Instead a mark is painted as a path cut to the track's outline, and the fill as the whole rounded track
//! shown up to an edge (GPUI's moving fill, our patch: `vendor/README.md`). The edge runs on by itself: the window moves
//! it with every frame it presents, without rendering anything again, so a bar is smooth though the state behind it
//! comes 20 times a second only.

use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, ContentMask, Div, FillMotion, Hsla, PathBuilder, Pixels, Window, canvas, div, point, px, rgb,
    size,
};

use crate::model::Progress;
use crate::theme::{alpha, color};

/// One part of a bar; later parts are drawn over earlier ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// From the left end to where `progress` is.
    Fill { progress: Progress, colour: Hsla },
    /// From `left` over `width`, both shares of the track's width.
    Mark { left: f32, width: f32, colour: Hsla },
}

impl Part {
    /// The fill up to `progress` (shown within 0 … 1), moving on as it does.
    pub fn fill(progress: Progress, colour: impl Into<Hsla>) -> Self {
        Self::Fill { progress, colour: colour.into() }
    }

    /// The fill up to `fraction`, standing.
    pub fn standing(fraction: f64, colour: impl Into<Hsla>) -> Self {
        Self::fill(Progress::standing(fraction), colour)
    }

    /// A vamp region over the fill (`vamp_soft` at 35 %), from `vamp_spans` as (left, width).
    pub fn vamp((left, width): (f32, f32)) -> Self {
        Self::Mark { left, width, colour: alpha(color::VAMP_SOFT, 0.35) }
    }
}

/// A track of `height` with `corner` radii and `parts` drawn in it, cut to its rounded ends. A `Div` with the
/// track's box, so the caller lays it out (`flex_1`, `w_full`).
pub fn fill_bar(height: Pixels, corner: Pixels, parts: impl IntoIterator<Item = Part>) -> Div {
    let parts: Vec<Part> = parts.into_iter().collect();
    div().relative().h(height).rounded(corner).bg(rgb(color::LINE)).child(
        canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, corner, &parts, window))
            .absolute()
            .size_full(),
    )
}

/// `progress` filling its box from the left, cut to its `corner`s, without a track (a soundboard button's); the caller
/// lays it out.
pub fn progress_fill(progress: Progress, colour: Hsla, corner: Pixels) -> Div {
    let parts = [Part::fill(progress, colour)];
    div().child(
        canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, corner, &parts, window))
            .absolute()
            .size_full(),
    )
}

/// `progress` filling its box from the left as [`progress_fill`] does, but shown only along the box's bottom `height`:
/// a bar along the bottom edge of something with `corner` radii, which its rounded corners cut (a notice's time). The
/// caller lays it over that box.
pub fn bottom_edge_fill(progress: Progress, colour: Hsla, corner: Pixels, height: Pixels) -> Div {
    div().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let strip = Bounds {
                    origin: point(bounds.origin.x, bounds.bottom() - height),
                    size: size(bounds.size.width, height),
                };
                window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                    window.paint_moving_fill(bounds, corner, colour, motion(progress))
                });
            },
        )
        .absolute()
        .size_full(),
    )
}

fn paint(bounds: Bounds<Pixels>, corner: Pixels, parts: &[Part], window: &mut Window) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    for part in parts {
        let (left, share, colour) = match *part {
            Part::Fill { progress, colour } => {
                window.paint_moving_fill(bounds, corner, colour, motion(progress));
                continue;
            }
            Part::Mark { left, width, colour } => (left, width, colour),
        };
        let start = left * width;
        let outline = outline(start, start + share * width, width, height, f32::from(corner));
        let Some((first, rest)) = outline.split_first() else { continue };
        let at = |(x, y): (f32, f32)| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
        let mut path = PathBuilder::fill();
        path.move_to(at(*first));
        for &corner_point in rest {
            path.line_to(at(corner_point));
        }
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, colour);
        }
    }
}

/// `progress` as the window moves the fill's edge; one without a time stands.
fn motion(progress: Progress) -> FillMotion {
    let per_second = if progress.at.is_some() { progress.per_sec as f32 } else { 0.0 };
    FillMotion {
        fraction: progress.fraction.clamp(0.0, 1.0) as f32,
        per_second,
        since: progress.at.unwrap_or_else(Instant::now),
        upward: false,
    }
}

/// Steps across each rounded end; enough for a smooth curve at the few pixels a bar's corner has.
const STEPS: usize = 8;

/// The polygon, in the track's own coordinates, of the track's area between `start` and `end` (pixels from its left
/// edge): along the top from left to right, then along the bottom back. The track is `width` × `height` with
/// `corner` radii (limited to half its height and width, as CSS does). Empty when nothing of it is visible.
fn outline(start: f32, end: f32, width: f32, height: f32, corner: f32) -> Vec<(f32, f32)> {
    let (start, end) = (start.max(0.0), end.min(width));
    if end - start <= 0.0 || height <= 0.0 {
        return Vec::new();
    }
    let radius = corner.min(height / 2.0).min(width / 2.0).max(0.0);
    // How far the top edge is pushed down at `x` by the rounded ends.
    let inset = |x: f32| {
        let from_end = x.min(width - x);
        if from_end >= radius {
            return 0.0;
        }
        let across = radius - from_end;
        radius - (radius * radius - across * across).max(0.0).sqrt()
    };
    let mut xs = vec![start];
    for (from, to) in [(0.0, radius), (width - radius, width)] {
        xs.extend((0..=STEPS).map(|step| from + (to - from) * step as f32 / STEPS as f32));
    }
    xs.push(end);
    xs.retain(|&x| x >= start && x <= end);
    xs.sort_by(f32::total_cmp);
    xs.dedup();
    let top = xs.iter().map(|&x| (x, inset(x)));
    let bottom = xs.iter().rev().map(|&x| (x, height - inset(x)));
    top.chain(bottom).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_fill_moves_on_from_when_its_progress_was_right() {
        let at = Instant::now();
        let running = motion(Progress { fraction: 0.5, per_sec: 0.1, at: Some(at) });
        assert!((running.at(at + Duration::from_secs(2)) - 0.7).abs() < 1e-6);
        assert_eq!(running.at(at + Duration::from_secs(60)), 1.0, "not past the end");
        let standing = motion(Progress::standing(0.5));
        assert_eq!(standing.at(Instant::now() + Duration::from_secs(60)), 0.5);
        // Without knowing when it was right, it can't move on.
        let unknown = motion(Progress { fraction: 0.5, per_sec: 0.1, at: None });
        assert_eq!(unknown.per_second, 0.0);
    }

    #[test]
    fn a_part_in_the_middle_is_a_rectangle() {
        assert_eq!(
            outline(20.0, 40.0, 100.0, 6.0, 3.0),
            vec![(20.0, 0.0), (40.0, 0.0), (40.0, 6.0), (20.0, 6.0)]
        );
    }

    #[test]
    fn the_ends_follow_the_rounding() {
        let shape = outline(0.0, 100.0, 100.0, 6.0, 9999.0);
        // A pill: both ends come to a point at half the height.
        assert_eq!(shape.first(), Some(&(0.0, 3.0)));
        assert!(shape.contains(&(100.0, 3.0)));
        // Past the rounding the edges are straight.
        assert!(shape.contains(&(3.0, 0.0)) && shape.contains(&(97.0, 6.0)));
        // A part ending inside the right end's curve is cut by it.
        let cut = outline(0.0, 99.0, 100.0, 6.0, 9999.0);
        let (_, top) = cut.iter().copied().find(|&(x, _)| x == 99.0).unwrap();
        assert!(top > 0.5 && top < 3.0);
    }

    #[test]
    fn nothing_outside_the_track() {
        assert!(outline(0.0, 0.0, 100.0, 6.0, 3.0).is_empty());
        assert!(outline(120.0, 140.0, 100.0, 6.0, 3.0).is_empty());
        assert_eq!(
            outline(-10.0, 200.0, 100.0, 4.0, 0.0),
            vec![(0.0, 0.0), (100.0, 0.0), (100.0, 4.0), (0.0, 4.0)]
        );
    }
}
