//! How a fade moves: in what it goes by even steps ([`FadeDomain`]) and its shape over time ([`FadeShape`]), one of a
//! few made ones or drawn through points with handles. Fades of levels use both; a pan or rate cue has no domain, its
//! curve stays in [`FadeDomain::Amplitude`], even steps of the value.
//!
//! In the show file a curve that programs before version 6 know is written as they do ([`OldCurve`], one name); any
//! other as an object. What such a name means never changes.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Points of a drawn curve at most, its two ends included.
pub const CURVE_POINTS_MAX: usize = 16;
/// Two points of a drawn curve are at least this share of the fade's time apart.
pub const CURVE_POINT_GAP: f64 = 0.005;

/// What a fade moves evenly in where its shape is linear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeDomain {
    /// The travel of a mixing desk's fader.
    Fader,
    /// Decibels (to and from silence via the show's minimum level).
    #[default]
    Decibel,
    Amplitude,
}

/// How much of its way a fade has made over its time.
#[derive(Clone, Debug, PartialEq)]
pub enum FadeShape {
    Linear,
    /// Smoothstep: gentle start and end.
    SCurve,
    /// Leaves slowly, arrives fast.
    EaseIn,
    /// Leaves fast, arrives slowly.
    EaseOut,
    /// Slow near the louder level, whichever way the fade goes: ease in downwards, ease out upwards. A fade cue to a
    /// level can go either way; where the way is known, one of the two is used instead ([`FadeCurve::along`]).
    SlowTop,
    /// Slow near the quieter level.
    SlowBottom,
    /// Drawn: 2 to [`CURVE_POINTS_MAX`] points, as [`tidy_points`] leaves them.
    Custom(Vec<CurvePoint>),
}

/// A point of a drawn curve, with the handles that say how steep the curve is around it (a cubic Bézier curve between
/// two points).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    /// Share of the time, 0…1.
    pub x: f64,
    /// Share of the way, 0…1.
    pub y: f64,
    /// The handle towards the point before, from this one (`x` at most 0).
    #[serde(default, skip_serializing_if = "is_origin")]
    pub before: [f64; 2],
    /// The handle towards the next point, from this one (`x` at least 0).
    #[serde(default, skip_serializing_if = "is_origin")]
    pub after: [f64; 2],
    /// Its handles move by themselves instead of staying in line.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub corner: bool,
}

fn is_origin(handle: &[f64; 2]) -> bool {
    *handle == [0.0, 0.0]
}

/// The library preset a curve was taken from. Only for showing and updating it: the curve has all it needs itself. A
/// curve changed by hand has none, so where the preset differs it was changed since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurveRef {
    pub library: Uuid,
    pub preset: String,
    /// Its name then, for machines without the library.
    #[serde(default)]
    pub name: String,
}

/// The curve of a fade.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "FileCurve", into = "FileCurve")]
pub struct FadeCurve {
    pub domain: FadeDomain,
    pub shape: FadeShape,
    pub preset: Option<CurveRef>,
}

/// Slow at the top in dB, as fade cues have had from the start.
impl Default for FadeCurve {
    fn default() -> Self {
        Self::SLOW_TOP
    }
}

impl FadeCurve {
    pub const LINEAR: Self = Self::new(FadeDomain::Amplitude, FadeShape::Linear);
    /// The default of what is no level (pan, rate).
    pub const S_CURVE: Self = Self::new(FadeDomain::Amplitude, FadeShape::SCurve);
    /// Even steps in dB: quiet soon (the default of panic).
    pub const DECIBEL: Self = Self::new(FadeDomain::Decibel, FadeShape::Linear);
    /// The default of ducking.
    pub const DECIBEL_S: Self = Self::new(FadeDomain::Decibel, FadeShape::SCurve);
    pub const SLOW_TOP: Self = Self::new(FadeDomain::Decibel, FadeShape::SlowTop);
    pub const SLOW_BOTTOM: Self = Self::new(FadeDomain::Decibel, FadeShape::SlowBottom);
    /// The default of a fade-in: up quickly, settling gently.
    pub const FADE_IN: Self = Self::new(FadeDomain::Decibel, FadeShape::EaseOut);
    /// The default of a fade-out: up long, then down.
    pub const FADE_OUT: Self = Self::new(FadeDomain::Decibel, FadeShape::EaseIn);

    pub const fn new(domain: FadeDomain, shape: FadeShape) -> Self {
        Self { domain, shape, preset: None }
    }

    /// The same for a fade that goes up (`rising`) or down: slow at the top and at the bottom become ease in or out.
    pub fn along(self, rising: bool) -> Self {
        let shape = match (self.shape, rising) {
            (FadeShape::SlowTop, true) | (FadeShape::SlowBottom, false) => FadeShape::EaseOut,
            (FadeShape::SlowTop, false) | (FadeShape::SlowBottom, true) => FadeShape::EaseIn,
            (shape, _) => shape,
        };
        Self { shape, ..self }
    }

    /// As the curve of a pan or rate cue: its shape in even steps of the value.
    pub fn plain(self) -> Self {
        Self { domain: FadeDomain::Amplitude, ..self }
    }

    /// Without the note of the preset it came from.
    pub fn unnoted(&self) -> Self {
        Self { preset: None, ..self.clone() }
    }

    /// The curve that brings back what this one moved, the same way backwards in time.
    pub fn reversed(&self) -> Self {
        Self::new(self.domain, self.shape.reversed())
    }

    /// Whether a program before show file version 6 knows it.
    pub(crate) fn is_old(&self) -> bool {
        OldCurve::of(self).is_some()
    }
}

impl FadeShape {
    /// Share of the way at `t` of the time, both 0…1; `rising`: the fade goes up.
    pub fn at(&self, t: f64, rising: bool) -> f64 {
        let t = t.clamp(0.0, 1.0);
        let (ease_in, ease_out) = (t * t, t * (2.0 - t));
        match self {
            Self::Linear => t,
            Self::SCurve => t * t * (3.0 - 2.0 * t),
            Self::EaseIn => ease_in,
            Self::EaseOut => ease_out,
            Self::SlowTop => {
                if rising {
                    ease_out
                } else {
                    ease_in
                }
            }
            Self::SlowBottom => {
                if rising {
                    ease_in
                } else {
                    ease_out
                }
            }
            Self::Custom(points) => points_at(points, t),
        }
    }

    /// The shape as points, to draw on: a made one exactly, `rising` as in [`FadeShape::at`].
    pub fn points(&self, rising: bool) -> Vec<CurvePoint> {
        const THIRD: f64 = 1.0 / 3.0;
        let ends = |after: f64, before: f64| {
            vec![
                CurvePoint { after: [THIRD, after], ..CurvePoint::default() },
                CurvePoint { x: 1.0, y: 1.0, before: [-THIRD, before], ..CurvePoint::default() },
            ]
        };
        let (ease_in, ease_out) = ((0.0, -2.0 * THIRD), (2.0 * THIRD, 0.0));
        let (after, before) = match self {
            Self::Linear => (THIRD, -THIRD),
            Self::SCurve => (0.0, 0.0),
            Self::EaseIn => ease_in,
            Self::EaseOut => ease_out,
            Self::SlowTop => {
                if rising {
                    ease_out
                } else {
                    ease_in
                }
            }
            Self::SlowBottom => {
                if rising {
                    ease_in
                } else {
                    ease_out
                }
            }
            Self::Custom(points) => return points.clone(),
        };
        ends(after, before)
    }

    /// The same way backwards in time.
    fn reversed(&self) -> Self {
        match self {
            Self::EaseIn => Self::EaseOut,
            Self::EaseOut => Self::EaseIn,
            Self::Custom(points) => {
                let turned = |[x, y]: [f64; 2]| [-x, -y];
                Self::Custom(
                    points
                        .iter()
                        .rev()
                        .map(|p| CurvePoint {
                            x: 1.0 - p.x,
                            y: 1.0 - p.y,
                            before: turned(p.after),
                            after: turned(p.before),
                            corner: p.corner,
                        })
                        .collect(),
                )
            }
            // The rest are their own mirror image, or slow at a level, which stays the same level.
            shape => shape.clone(),
        }
    }
}

/// Share of the way of a drawn curve at `t` (0…1) of the time.
fn points_at(points: &[CurvePoint], t: f64) -> f64 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else { return t };
    if t <= first.x {
        return first.y;
    }
    let Some(next) = points.iter().position(|p| p.x >= t).filter(|&next| next > 0) else { return last.y };
    let (a, b) = (&points[next - 1], &points[next]);
    bezier(a.y, a.y + a.after[1], b.y + b.before[1], b.y, bezier_time(a, b, t))
}

/// A cubic Bézier curve's value at `u` (0…1).
pub fn bezier(a: f64, b: f64, c: f64, d: f64, u: f64) -> f64 {
    let v = 1.0 - u;
    v * v * v * a + 3.0 * v * v * u * b + 3.0 * v * u * u * c + u * u * u * d
}

/// Where on the curve between `a` and `b` (0…1) the time `x` lies. The handles stay between the points, so the time
/// only goes forward along it.
pub fn bezier_time(a: &CurvePoint, b: &CurvePoint, x: f64) -> f64 {
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..32 {
        let middle = (low + high) / 2.0;
        if bezier(a.x, a.x + a.after[0], b.x + b.before[0], b.x, middle) < x {
            low = middle;
        } else {
            high = middle;
        }
    }
    (low + high) / 2.0
}

/// Points as a drawn curve needs them: in order and apart, the first at the start of the way and the last at its end,
/// every handle between its point and the neighbour's and within the way. `None` if they make no curve (fewer than two,
/// or a value that is no number).
pub fn tidy_points(mut points: Vec<CurvePoint>) -> Option<Vec<CurvePoint>> {
    let numbers = |p: &CurvePoint| [p.x, p.y, p.before[0], p.before[1], p.after[0], p.after[1]];
    if points.len() < 2 || !points.iter().flat_map(numbers).all(f64::is_finite) {
        return None;
    }
    points.sort_by(|a, b| a.x.total_cmp(&b.x));
    let mut last = points.pop()?;
    points.truncate(CURVE_POINTS_MAX - 1);
    (points[0].x, points[0].y, last.x, last.y) = (0.0, 0.0, 1.0, 1.0);
    let mut before = 0.0;
    let mut first = true;
    points.retain_mut(|p| {
        p.y = p.y.clamp(0.0, 1.0);
        let keep = std::mem::take(&mut first)
            || (p.x - before >= CURVE_POINT_GAP * 0.999 && 1.0 - p.x >= CURVE_POINT_GAP * 0.999);
        if keep {
            before = p.x;
        }
        keep
    });
    points.push(last);
    for i in 0..points.len() {
        let back = i.checked_sub(1).map_or(0.0, |i| points[i].x - points[i + 1].x);
        let ahead = points.get(i + 1).map_or(0.0, |next| next.x - points[i].x);
        let p = &mut points[i];
        let rise = |y: f64| y.clamp(-p.y, 1.0 - p.y);
        let (before, after) = (p.before, p.after);
        p.before = if back == 0.0 { [0.0; 2] } else { [before[0].clamp(back, 0.0), rise(before[1])] };
        p.after = if ahead == 0.0 { [0.0; 2] } else { [after[0].clamp(0.0, ahead), rise(after[1])] };
    }
    Some(points)
}

/// The curves programs before show file version 6 know, by their names there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OldCurve {
    Linear,
    SCurve,
    Decibel,
    DecibelS,
    DecibelSlowTop,
    DecibelSlowBottom,
}

impl OldCurve {
    const ALL: [Self; 6] = [
        Self::Linear,
        Self::SCurve,
        Self::Decibel,
        Self::DecibelS,
        Self::DecibelSlowTop,
        Self::DecibelSlowBottom,
    ];

    fn curve(self) -> FadeCurve {
        match self {
            Self::Linear => FadeCurve::LINEAR,
            Self::SCurve => FadeCurve::S_CURVE,
            Self::Decibel => FadeCurve::DECIBEL,
            Self::DecibelS => FadeCurve::DECIBEL_S,
            Self::DecibelSlowTop => FadeCurve::SLOW_TOP,
            Self::DecibelSlowBottom => FadeCurve::SLOW_BOTTOM,
        }
    }

    fn of(curve: &FadeCurve) -> Option<Self> {
        Self::ALL.into_iter().find(|old| old.curve() == *curve)
    }
}

/// A curve in the show file: an old one's name, any other as an object.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum FileCurve {
    Old(OldCurve),
    New {
        #[serde(default)]
        domain: FadeDomain,
        shape: ShapeName,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        points: Vec<CurvePoint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<CurveRef>,
    },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ShapeName {
    Linear,
    SCurve,
    EaseIn,
    EaseOut,
    SlowTop,
    SlowBottom,
    Custom,
}

impl From<FadeCurve> for FileCurve {
    fn from(curve: FadeCurve) -> Self {
        if let Some(old) = OldCurve::of(&curve) {
            return Self::Old(old);
        }
        let (shape, points) = match curve.shape {
            FadeShape::Linear => (ShapeName::Linear, Vec::new()),
            FadeShape::SCurve => (ShapeName::SCurve, Vec::new()),
            FadeShape::EaseIn => (ShapeName::EaseIn, Vec::new()),
            FadeShape::EaseOut => (ShapeName::EaseOut, Vec::new()),
            FadeShape::SlowTop => (ShapeName::SlowTop, Vec::new()),
            FadeShape::SlowBottom => (ShapeName::SlowBottom, Vec::new()),
            FadeShape::Custom(points) => (ShapeName::Custom, points),
        };
        Self::New { domain: curve.domain, shape, points, preset: curve.preset }
    }
}

impl From<FileCurve> for FadeCurve {
    fn from(curve: FileCurve) -> Self {
        match curve {
            FileCurve::Old(old) => old.curve(),
            FileCurve::New { domain, shape, points, preset } => {
                let shape = match shape {
                    ShapeName::Linear => FadeShape::Linear,
                    ShapeName::SCurve => FadeShape::SCurve,
                    ShapeName::EaseIn => FadeShape::EaseIn,
                    ShapeName::EaseOut => FadeShape::EaseOut,
                    ShapeName::SlowTop => FadeShape::SlowTop,
                    ShapeName::SlowBottom => FadeShape::SlowBottom,
                    ShapeName::Custom => tidy_points(points).map_or(FadeShape::Linear, FadeShape::Custom),
                };
                Self { domain, shape, preset }
            }
        }
    }
}

/// The curves of a sound's or playlist's fade-in and fade-out. Before show file version 6 both had one, slow at the
/// same level: `curve` in the file, still written where it says all.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "FileCurves", into = "FileCurves")]
pub struct FadeCurves {
    pub fade_in: FadeCurve,
    pub fade_out: FadeCurve,
}

impl Default for FadeCurves {
    fn default() -> Self {
        Self::both(FadeCurve::SLOW_TOP)
    }
}

impl FadeCurves {
    /// One curve for both, each in its direction.
    pub fn both(curve: FadeCurve) -> Self {
        Self { fade_in: curve.clone().along(true), fade_out: curve.along(false) }
    }

    fn old(&self) -> Option<OldCurve> {
        OldCurve::ALL.into_iter().find(|old| Self::both(old.curve()) == *self)
    }

    /// Whether a program before show file version 6 knows them.
    pub(crate) fn is_old(&self) -> bool {
        self.old().is_some()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct FileCurves {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    curve: Option<FadeCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fade_in_curve: Option<FadeCurve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fade_out_curve: Option<FadeCurve>,
}

impl From<FadeCurves> for FileCurves {
    fn from(curves: FadeCurves) -> Self {
        match curves.old() {
            Some(OldCurve::DecibelSlowTop) if crate::model::writing_file() => Self::default(),
            Some(old) => Self { curve: Some(old.curve()), ..Self::default() },
            None => Self {
                curve: None,
                fade_in_curve: Some(curves.fade_in),
                fade_out_curve: Some(curves.fade_out),
            },
        }
    }
}

impl From<FileCurves> for FadeCurves {
    fn from(file: FileCurves) -> Self {
        let both = Self::both(file.curve.unwrap_or_default());
        Self {
            fade_in: file.fade_in_curve.map_or(both.fade_in, |curve| curve.along(true)),
            fade_out: file.fade_out_curve.map_or(both.fade_out, |curve| curve.along(false)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f64, y: f64, before: [f64; 2], after: [f64; 2]) -> CurvePoint {
        CurvePoint { x, y, before, after, corner: false }
    }

    fn drawn() -> FadeShape {
        FadeShape::Custom(
            tidy_points(vec![
                point(0.0, 0.0, [0.0; 2], [0.2, 0.3]),
                point(0.4, 0.5, [-0.1, 0.0], [0.3, 0.0]),
                point(1.0, 1.0, [-0.1, -0.4], [0.0; 2]),
            ])
            .unwrap(),
        )
    }

    fn json(curve: &FadeCurve) -> serde_json::Value {
        serde_json::to_value(curve).unwrap()
    }

    #[test]
    fn old_curves_keep_their_names_and_new_ones_are_objects() {
        for (name, curve) in [
            ("linear", FadeCurve::LINEAR),
            ("s_curve", FadeCurve::S_CURVE),
            ("decibel", FadeCurve::DECIBEL),
            ("decibel_s", FadeCurve::DECIBEL_S),
            ("decibel_slow_top", FadeCurve::SLOW_TOP),
            ("decibel_slow_bottom", FadeCurve::SLOW_BOTTOM),
        ] {
            assert_eq!(json(&curve), name);
            assert_eq!(serde_json::from_value::<FadeCurve>(name.into()).unwrap(), curve);
        }
        let fader = FadeCurve::new(FadeDomain::Fader, FadeShape::EaseIn);
        assert_eq!(json(&fader), serde_json::json!({ "domain": "fader", "shape": "ease_in" }));
        let library = Uuid::new_v4();
        let noted = CurveRef { library, preset: "slow".into(), name: "Slow burn".into() };
        let custom = FadeCurve { preset: Some(noted), ..FadeCurve::new(FadeDomain::Amplitude, drawn()) };
        // Also an old curve taken from a preset is a new one: old programs would lose the note.
        let named = FadeCurve { preset: custom.preset.clone(), ..FadeCurve::LINEAR };
        for curve in [fader, custom, named] {
            assert!(!curve.is_old());
            assert_eq!(serde_json::from_value::<FadeCurve>(json(&curve)).unwrap(), curve);
        }
    }

    #[test]
    fn one_curve_for_both_fades_is_slow_at_the_same_level() {
        let read = |json: serde_json::Value| serde_json::from_value::<FadeCurves>(json).unwrap();
        let old = read(serde_json::json!({ "curve": "decibel_slow_top" }));
        assert_eq!(old, FadeCurves { fade_in: FadeCurve::FADE_IN, fade_out: FadeCurve::FADE_OUT });
        assert_eq!(read(serde_json::json!({})), old, "what a missing curve means");
        for old in OldCurve::ALL {
            let curves = FadeCurves::both(old.curve());
            let json = serde_json::to_value(&curves).unwrap();
            assert_eq!(json, serde_json::json!({ "curve": old }), "written as old programs do");
            assert_eq!(read(json), curves);
            for i in 0..=10 {
                let t = f64::from(i) / 10.0;
                assert_eq!(curves.fade_in.shape.at(t, true), old.curve().shape.at(t, true));
                assert_eq!(curves.fade_out.shape.at(t, false), old.curve().shape.at(t, false));
            }
        }
        let apart = FadeCurves { fade_in: FadeCurve::LINEAR, ..FadeCurves::default() };
        assert!(!apart.is_old());
        let json = serde_json::to_value(&apart).unwrap();
        assert_eq!(json["fade_in_curve"], "linear");
        assert!(json.get("curve").is_none());
        assert_eq!(read(json), apart);
    }

    #[test]
    fn made_shapes_are_drawn_exactly_by_points() {
        for shape in [FadeShape::Linear, FadeShape::SCurve, FadeShape::EaseIn, FadeShape::EaseOut] {
            let points = FadeShape::Custom(shape.points(true));
            for i in 0..=100 {
                let t = f64::from(i) / 100.0;
                assert!((points.at(t, true) - shape.at(t, true)).abs() < 1e-9, "{shape:?} at {t}");
            }
        }
    }

    #[test]
    fn a_reversed_curve_goes_the_same_way_back() {
        for shape in [FadeShape::EaseIn, FadeShape::SCurve, drawn()] {
            let back = shape.reversed();
            for i in 0..=50 {
                let t = f64::from(i) / 50.0;
                assert!((1.0 - back.at(1.0 - t, false) - shape.at(t, true)).abs() < 1e-9, "{shape:?} at {t}");
            }
        }
    }

    #[test]
    fn points_are_brought_in_order_and_into_the_way() {
        let points = tidy_points(vec![
            point(1.0, 0.3, [-5.0, -5.0], [1.0, 1.0]),
            point(0.5, 7.0, [-0.9, 0.0], [0.9, 0.5]),
            point(0.501, 0.2, [0.0; 2], [0.0; 2]),
            point(0.1, 0.4, [-1.0, 0.0], [-1.0, 3.0]),
        ])
        .unwrap();
        assert_eq!(
            points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>(),
            [(0.0, 0.0), (0.5, 1.0), (1.0, 1.0)]
        );
        assert_eq!(points[1].before, [-0.5, 0.0]);
        assert_eq!(points[1].after, [0.5, 0.0]);
        assert_eq!((points[0].before, points[2].after), ([0.0; 2], [0.0; 2]));
        let shape = FadeShape::Custom(points);
        assert!((0..=100).all(|i| (0.0..=1.0).contains(&shape.at(f64::from(i) / 100.0, true))));
        assert!(tidy_points(vec![CurvePoint::default()]).is_none());
        assert!(tidy_points(vec![CurvePoint { x: f64::NAN, ..CurvePoint::default() }; 2]).is_none());
        let broken: FadeCurve = serde_json::from_str(r#"{ "domain": "fader", "shape": "custom" }"#).unwrap();
        assert_eq!(broken.shape, FadeShape::Linear, "a curve without points still opens");
    }
}
