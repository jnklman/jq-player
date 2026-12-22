//! What a pull on a drawn curve does to its points. Everything is in shares: `x` of the time, `y` of the way. The ends
//! stay where they are; whatever is done, [`tidy_points`] keeps the points a curve.

use jq_show::{CURVE_POINT_GAP, CURVE_POINTS_MAX, CurvePoint, bezier_time, tidy_points};

/// One of a point's two handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Before,
    After,
}

type Points = Vec<CurvePoint>;

fn tidied(points: Points) -> Points {
    tidy_points(points.clone()).unwrap_or(points)
}

/// Whether point `at` can be moved and removed: all but the ends.
pub fn is_inner(points: &[CurvePoint], at: usize) -> bool {
    at > 0 && at + 1 < points.len()
}

/// Point `at` at `x`, `y`, between its neighbours.
pub fn move_point(points: &[CurvePoint], at: usize, x: f64, y: f64) -> Points {
    let mut next = points.to_vec();
    if is_inner(points, at) {
        let (low, high) = (points[at - 1].x + CURVE_POINT_GAP, points[at + 1].x - CURVE_POINT_GAP);
        if low <= high {
            next[at].x = x.clamp(low, high);
        }
        next[at].y = y.clamp(0.0, 1.0);
    }
    tidied(next)
}

fn length([x, y]: [f64; 2]) -> f64 {
    x.hypot(y)
}

/// The handle of point `at` towards `side` pulled to `handle` (from the point); the other one turns with it, as long as
/// before, unless the point is a corner.
pub fn move_handle(points: &[CurvePoint], at: usize, side: Side, handle: [f64; 2]) -> Points {
    let mut next = points.to_vec();
    let inner = is_inner(points, at);
    let Some(point) = next.get_mut(at) else { return next };
    // Never past the point itself: the curve would go back in time.
    let handle = match side {
        Side::Before => [handle[0].min(0.0), handle[1]],
        Side::After => [handle[0].max(0.0), handle[1]],
    };
    let (moved, other) = match side {
        Side::Before => (&mut point.before, &mut point.after),
        Side::After => (&mut point.after, &mut point.before),
    };
    *moved = handle;
    let along = length(handle);
    if inner && !point.corner && along > 1e-9 {
        let scale = -length(*other) / along;
        *other = [handle[0] * scale, handle[1] * scale];
    }
    tidied(next)
}

/// The line between points `at` and `at + 1` pulled by `by`, where it is grabbed at `u` (0…1 along it).
pub fn bend(points: &[CurvePoint], at: usize, u: f64, by: [f64; 2]) -> Points {
    let Some([a, b]) = points.get(at..at + 2) else { return points.to_vec() };
    // Near an end hardly any pull reaches the line.
    let u = u.clamp(0.15, 0.85);
    let v = 1.0 - u;
    let (near_a, near_b) = (3.0 * v * v * u, 3.0 * v * u * u);
    // The handle nearer to the pointer moves more; together they bring the line to the pointer.
    let share = near_a * v + near_b * u;
    let pulled =
        |handle: [f64; 2], part: f64| [handle[0] + by[0] * part / share, handle[1] + by[1] * part / share];
    let (after, before) = (pulled(a.after, v), pulled(b.before, u));
    let next = move_handle(points, at, Side::After, after);
    move_handle(&next, at + 1, Side::Before, before)
}

/// The stretch between two points the time `x` lies in, and where along it (0…1).
pub fn stretch_at(points: &[CurvePoint], x: f64) -> Option<(usize, f64)> {
    let next = points.iter().position(|point| point.x >= x)?.max(1);
    let [a, b] = points.get(next - 1..=next)? else { return None };
    Some((next - 1, bezier_time(a, b, x)))
}

/// A new point on the line at the time `x`, which leaves the line as it is; with its place. `None` where there is no
/// room for one.
pub fn add_point(points: &[CurvePoint], x: f64) -> Option<(Points, usize)> {
    if points.len() >= CURVE_POINTS_MAX {
        return None;
    }
    let (at, u) = stretch_at(points, x)?;
    let (a, b) = (points[at], points[at + 1]);
    if x - a.x < CURVE_POINT_GAP || b.x - x < CURVE_POINT_GAP {
        return None;
    }
    // De Casteljau: the two halves of the same curve.
    let mix = |p: [f64; 2], q: [f64; 2]| [p[0] + (q[0] - p[0]) * u, p[1] + (q[1] - p[1]) * u];
    let away = |p: [f64; 2], from: [f64; 2]| [p[0] - from[0], p[1] - from[1]];
    let (start, end) = ([a.x, a.y], [b.x, b.y]);
    let (c1, c2) = ([a.x + a.after[0], a.y + a.after[1]], [b.x + b.before[0], b.y + b.before[1]]);
    let (first, middle, last) = (mix(start, c1), mix(c1, c2), mix(c2, end));
    let (left, right) = (mix(first, middle), mix(middle, last));
    let new = mix(left, right);
    let mut next = points.to_vec();
    next[at].after = away(first, start);
    next[at + 1].before = away(last, end);
    let point =
        CurvePoint { x: new[0], y: new[1], before: away(left, new), after: away(right, new), corner: false };
    next.insert(at + 1, point);
    Some((tidied(next), at + 1))
}

/// Without point `at`.
pub fn remove_point(points: &[CurvePoint], at: usize) -> Points {
    let mut next = points.to_vec();
    if is_inner(points, at) {
        next.remove(at);
    }
    tidied(next)
}

/// Point `at` as a corner, whose handles move by themselves, or smooth: they are put in line then, between where they
/// were.
pub fn set_corner(points: &[CurvePoint], at: usize, corner: bool) -> Points {
    let mut next = points.to_vec();
    if !is_inner(points, at) {
        return next;
    }
    let point = &mut next[at];
    point.corner = corner;
    if !corner {
        let (before, after) = (length(point.before), length(point.after));
        let unit = |handle: [f64; 2], length: f64| {
            if length > 1e-9 { [handle[0] / length, handle[1] / length] } else { [0.0; 2] }
        };
        let (back, ahead) = (unit(point.before, before), unit(point.after, after));
        let line = [ahead[0] - back[0], ahead[1] - back[1]];
        let line = unit(line, length(line));
        if line != [0.0; 2] {
            point.before = [-line[0] * before, -line[1] * before];
            point.after = [line[0] * after, line[1] * after];
        }
    }
    tidied(next)
}

#[cfg(test)]
mod tests {
    use jq_show::FadeShape;

    use super::*;

    fn at(points: &[CurvePoint], t: f64) -> f64 {
        FadeShape::Custom(points.to_vec()).at(t, true)
    }

    fn two() -> Points {
        FadeShape::SCurve.points(true)
    }

    #[test]
    fn a_new_point_leaves_the_line_as_it_is() {
        let (points, place) = add_point(&two(), 0.3).unwrap();
        assert_eq!((points.len(), place), (3, 1));
        for i in 0..=20 {
            let t = f64::from(i) / 20.0;
            assert!((at(&points, t) - at(&two(), t)).abs() < 1e-6, "at {t}");
        }
        assert!(add_point(&points, points[1].x).is_none(), "no two at one time");
        assert_eq!(remove_point(&points, 1).len(), 2);
        assert_eq!(remove_point(&points, 0).len(), 3, "an end stays");
    }

    #[test]
    fn points_stay_between_their_neighbours() {
        let (points, _) = add_point(&two(), 0.5).unwrap();
        let moved = move_point(&points, 1, 2.0, -1.0);
        assert!(moved[1].x < 1.0 && moved[1].y == 0.0);
        assert_eq!(move_point(&points, 0, 0.5, 0.5), points, "an end stays");
    }

    #[test]
    fn the_handles_of_a_smooth_point_stay_in_line() {
        let (points, _) = add_point(&two(), 0.5).unwrap();
        let turned = move_handle(&points, 1, Side::After, [0.1, 0.0]);
        assert!(turned[1].before[1].abs() < 1e-9 && turned[1].before[0] < 0.0, "{:?}", turned[1]);
        let corner = set_corner(&points, 1, true);
        let bent = move_handle(&corner, 1, Side::After, [0.1, 0.0]);
        assert_eq!(bent[1].before, corner[1].before, "of a corner each by itself");
        let smooth = set_corner(&bent, 1, false)[1];
        let cross = smooth.before[0] * smooth.after[1] - smooth.before[1] * smooth.after[0];
        assert!(cross.abs() < 1e-9 && smooth.before[0] < 0.0 && smooth.after[0] > 0.0, "{smooth:?}");
    }

    #[test]
    fn the_line_follows_a_pull() {
        let points = FadeShape::Linear.points(true);
        let (stretch, u) = stretch_at(&points, 0.5).unwrap();
        let bent = bend(&points, stretch, u, [0.0, 0.2]);
        assert!((at(&bent, 0.5) - 0.7).abs() < 1e-6, "{}", at(&bent, 0.5));
        assert_eq!((bent[0].x, bent[0].y, bent[1].x, bent[1].y), (0.0, 0.0, 1.0, 1.0));
    }
}
