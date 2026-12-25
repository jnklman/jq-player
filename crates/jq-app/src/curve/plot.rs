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
