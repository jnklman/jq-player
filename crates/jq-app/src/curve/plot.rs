//! Drawing curves: the frame a curve lies in ([`Frame`]) and the lines, handles and points in it.

use gpui_kit::{BorderStyle, Hsla, PathBuilder};
use gpui_kit::{Bounds, Pixels, Point, Window, fill, outline, point, px, rgb, size};
use jq_show::{CurvePoint, FadeShape};

use super::Way;
use crate::theme::{alpha, color};

/// Where a curve is drawn: the time from left to right, the level from the bottom up.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub bounds: Bounds<Pixels>,
    pub way: Way,
}

impl Frame {
    /// Where the share `x` of the time and `y` of the way is.
    pub fn place(&self, x: f64, y: f64) -> Point<Pixels> {
        let up = if self.way.rising() { y } else { 1.0 - y };
        let Bounds { origin, size } = self.bounds;
        point(origin.x + size.width * x as f32, origin.y + size.height * (1.0 - up) as f32)
    }

    /// The shares of time and way at `at`: [`Frame::place`] the other way round, also outside the frame.
    pub fn shares(&self, at: Point<Pixels>) -> [f64; 2] {
        let Bounds { origin, size } = self.bounds;
        let x = f64::from((at.x - origin.x) / size.width.max(px(1.0)));
        let up = 1.0 - f64::from((at.y - origin.y) / size.height.max(px(1.0)));
        [x, if self.way.rising() { up } else { 1.0 - up }]
    }

    /// Where the tip of a point's handle is.
    pub fn tip(&self, of: &CurvePoint, handle: [f64; 2]) -> Point<Pixels> {
        self.place(of.x + handle[0], of.y + handle[1])
    }

    /// The line of `shape`, a dot every few pixels.
    pub fn line(&self, shape: &FadeShape) -> Vec<Point<Pixels>> {
        let steps = ((f32::from(self.bounds.size.width) / 2.0).ceil() as usize).clamp(8, 400);
        let at = |step| shape.at(step as f64 / steps as f64, self.way.rising());
        self.dots(&(0..=steps).map(at).collect::<Vec<_>>())
    }

    /// The line through `heights` (shares of the way) at even steps of the time.
    pub fn dots(&self, heights: &[f64]) -> Vec<Point<Pixels>> {
        let steps = heights.len().saturating_sub(1).max(1) as f64;
        heights.iter().enumerate().map(|(step, y)| self.place(step as f64 / steps, *y)).collect()
    }
}

/// A line through `dots`.
pub fn paint_line(dots: &[Point<Pixels>], width: f32, colour: impl Into<Hsla>, window: &mut Window) {
    let Some((first, rest)) = dots.split_first() else { return };
    let mut path = PathBuilder::stroke(px(width));
    path.move_to(*first);
    rest.iter().for_each(|dot| path.line_to(*dot));
    if let Ok(path) = path.build() {
        window.paint_path(path, colour.into());
    }
}

/// What lies between the line through `dots` and the height `to`.
pub fn paint_area(dots: &[Point<Pixels>], to: Pixels, colour: impl Into<Hsla>, window: &mut Window) {
    let (Some(first), Some(last)) = (dots.first(), dots.last()) else { return };
    let mut path = PathBuilder::fill();
    path.move_to(point(first.x, to));
    dots.iter().for_each(|dot| path.line_to(*dot));
    path.line_to(point(last.x, to));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, colour.into());
    }
}

/// A smooth curve through dots that go from left to right (a monotone cubic with Steffen's slopes). Between two dots it
/// never leaves the heights they have, so a peak is as high as its dot and nothing swings beside it.
pub struct SmoothLine {
    start: Point<Pixels>,
    /// To each further dot: the two control points before it, and the dot.
    pieces: Vec<[Point<Pixels>; 3]>,
}

impl SmoothLine {
    /// `None` without dots.
    pub fn through(dots: &[Point<Pixels>]) -> Option<Self> {
        let start = *dots.first()?;
        let slope = |from: usize| {
            let by = dots[from + 1] - dots[from];
            if by.x > px(0.0) { by.y / by.x } else { 0.0 }
        };
        let last = dots.len() - 1;
        // How steep the curve is at a dot: level where the way turns, and never so steep that it would overshoot.
        let steep = |at: usize| {
            if at == 0 || at == last {
                return if last == 0 { 0.0 } else { slope(at.min(last - 1)) };
            }
            let (before, after) = (slope(at - 1), slope(at));
            if before * after <= 0.0 {
                return 0.0;
            }
            let (left, right) = (dots[at].x - dots[at - 1].x, dots[at + 1].x - dots[at].x);
            let mean = (before * f32::from(right) + after * f32::from(left)) / f32::from(left + right);
            (2.0 * before.abs().min(after.abs())).min(mean.abs()).copysign(mean)
        };
        let mut steep_before = steep(0);
        let pieces = (1..dots.len()).map(|at| {
            let (from, to, steep_after) = (dots[at - 1], dots[at], steep(at));
            let third = (to.x - from.x) / 3.0;
            let piece = [
                point(from.x + third, from.y + third * steep_before),
                point(to.x - third, to.y - third * steep_after),
                to,
            ];
            steep_before = steep_after;
            piece
        });
        Some(Self { start, pieces: pieces.collect() })
    }

    fn trace(&self, path: &mut PathBuilder) {
        for [first, second, to] in &self.pieces {
            path.cubic_bezier_to(*to, *first, *second);
        }
    }

    pub fn paint(&self, width: f32, colour: impl Into<Hsla>, window: &mut Window) {
        let mut path = PathBuilder::stroke(px(width));
        path.move_to(self.start);
        self.trace(&mut path);
        if let Ok(path) = path.build() {
            window.paint_path(path, colour.into());
        }
    }

    /// What lies between the curve and the height `to`.
    pub fn paint_area(&self, to: Pixels, colour: impl Into<Hsla>, window: &mut Window) {
        let end = self.pieces.last().map_or(self.start, |[.., end]| *end);
        let mut path = PathBuilder::fill();
        path.move_to(point(self.start.x, to));
        path.line_to(self.start);
        self.trace(&mut path);
        path.line_to(point(end.x, to));
        path.close();
        if let Ok(path) = path.build() {
            window.paint_path(path, colour.into());
        }
    }
}

/// What lies under the line, down to the frame's bottom.
pub fn paint_under(frame: &Frame, dots: &[Point<Pixels>], window: &mut Window) {
    paint_area(dots, frame.bounds.bottom(), alpha(color::FADE, 0.10), window);
}

fn around(middle: Point<Pixels>, side: f32) -> Bounds<Pixels> {
    let half = px(side / 2.0);
    Bounds::new(point(middle.x - half, middle.y - half), size(px(side), px(side)))
}

/// A handle: a thin line from its point to a small round tip.
pub fn paint_handle(from: Point<Pixels>, tip: Point<Pixels>, window: &mut Window) {
    paint_line(&[from, tip], 1.0, rgb(color::PRIMARY), window);
    window.paint_quad(fill(around(tip, 8.0), rgb(color::PRIMARY)).corner_radii(px(4.0)));
}

/// A point: round, an end square; filled while selected.
pub fn paint_point(at: Point<Pixels>, end: bool, selected: bool, window: &mut Window) {
    let radius = px(if end { 1.5 } else { 5.0 });
    let bounds = around(at, if end { 8.0 } else { 10.0 });
    let inside = if selected { color::FADE } else { color::CANVAS };
    window.paint_quad(fill(bounds, rgb(inside)).corner_radii(radius));
    window.paint_quad(
        outline(bounds, rgb(color::FADE), BorderStyle::Solid).corner_radii(radius).border_widths(px(1.5)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(heights: &[f32]) -> Vec<Point<Pixels>> {
        heights.iter().enumerate().map(|(i, y)| point(px(i as f32 * 5.0), px(*y))).collect()
    }

    /// A cubic lies within its control points, so these say how high the curve can go.
    #[test]
    fn a_smooth_line_never_overshoots() {
        let dots = dots(&[90.0, 90.0, 3.0, 3.0, 80.0, 78.0, 79.0, 90.0, 0.0, 90.0, 60.0, 30.0, 29.0]);
        let line = SmoothLine::through(&dots).unwrap();
        assert_eq!(line.start, dots[0]);
        assert_eq!(line.pieces.len(), dots.len() - 1);
        for (ends, piece) in dots.windows(2).zip(&line.pieces) {
            let (low, high) = (ends[0].y.min(ends[1].y), ends[0].y.max(ends[1].y));
            assert_eq!(piece[2], ends[1]);
            for control in piece {
                assert!(
                    control.y >= low - px(1e-3) && control.y <= high + px(1e-3),
                    "{control:?} in {ends:?}"
                );
                assert!(control.x >= ends[0].x && control.x <= ends[1].x);
            }
        }
    }

    /// It goes on through a dot in the direction in which it came, also where the dots are not evenly spaced.
    #[test]
    fn a_smooth_line_has_no_corners() {
        let mut dots = dots(&[90.0, 70.0, 20.0, 10.0, 40.0, 41.0, 90.0]);
        dots[3].x += px(2.0);
        let line = SmoothLine::through(&dots).unwrap();
        for (at, pair) in line.pieces.windows(2).enumerate() {
            let ([_, before, dot], [after, ..]) = (pair[0], pair[1]);
            let (into, out) =
                ((dot.y - before.y) / (dot.x - before.x), (after.y - dot.y) / (after.x - dot.x));
            assert!((into - out).abs() < 1e-3, "{at}: {into} {out}");
        }
        let straight = SmoothLine::through(&[point(px(0.0), px(1.0)), point(px(3.0), px(4.0))]).unwrap();
        assert_eq!(straight.pieces, [[1.0, 2.0, 3.0].map(|x| point(px(x), px(1.0 + x)))]);
    }

    #[test]
    fn a_smooth_line_takes_few_dots() {
        assert!(SmoothLine::through(&[]).is_none());
        assert!(SmoothLine::through(&dots(&[4.0])).unwrap().pieces.is_empty());
    }
}
