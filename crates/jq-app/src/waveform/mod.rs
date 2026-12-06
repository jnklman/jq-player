//! Positions of a sound cue on its waveform (`app/src/lib/waveform.ts`), shared by the inspector's small waveform
//! and the waveform dialog: what dragging a handle or double-clicking does, the fade envelope, the loudest peak
//! under a stretch of time. The peaks themselves come from [`peaks`]; the inspector's waveform is [`view`].

pub mod peaks;
pub mod view;

use jq_show::{FadeCurve, SoundCue, Vamp};

/// Shortest start–end and vamp, so the edges never cross.
const MIN_LENGTH: f64 = 0.01;

/// The positions in a file and the fades over them (`Times`); a drag edits a copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Times {
    pub start: f64,
    pub end: Option<f64>,
    pub vamps: Vec<Vamp>,
    pub marks: Vec<f64>,
    pub fade_in: f64,
    pub fade_out: f64,
    pub end_fade: bool,
    pub curve: FadeCurve,
}

impl Times {
    pub fn of(sound: &SoundCue) -> Self {
        Self {
            start: sound.start,
            end: sound.end,
            vamps: sound.vamps.clone(),
            marks: sound.marks.clone(),
            fade_in: sound.fade_in,
            fade_out: sound.fade_out,
            end_fade: sound.end_fade,
            curve: sound.curve,
        }
    }

    /// Start, end, vamps and marks are the same (`Positions`).
    pub fn same_positions(&self, other: &Self) -> bool {
        self.start == other.start
            && self.end == other.end
            && self.vamps == other.vamps
            && self.marks == other.marks
    }
}

/// A draggable handle on the waveform. The fades' handles are the waveform dialog's (not ported yet).
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    Start,
    End,
    FadeIn,
    FadeOut,
    VampStart(usize),
    VampEnd(usize),
    Mark(usize),
}

fn ms(secs: f64) -> f64 {
    (secs * 1000.0).round() / 1000.0
}

/// Moves `handle` of `times` to `pos` seconds in a file `duration` long (`dragHandle`).
pub fn drag_handle(times: &mut Times, handle: Handle, pos: f64, duration: f64) {
    let last = times.end.unwrap_or(duration).min(duration);
    match handle {
        Handle::Start => times.start = pos.min(last - MIN_LENGTH),
        Handle::End => times.end = Some(pos.max(times.start + MIN_LENGTH)),
        Handle::FadeIn => times.fade_in = ms((pos.min(last) - times.start).max(0.0)),
        Handle::FadeOut => times.fade_out = ms((last - pos.max(times.start)).max(0.0)),
        Handle::VampStart(i) => {
            if let Some(vamp) = times.vamps.get_mut(i) {
                vamp.start = pos.min(vamp.end - MIN_LENGTH);
            }
        }
        Handle::VampEnd(i) => {
            if let Some(vamp) = times.vamps.get_mut(i) {
                vamp.end = pos.max(vamp.start + MIN_LENGTH);
            }
        }
        Handle::Mark(i) => {
            if let Some(mark) = times.marks.get_mut(i) {
                *mark = pos;
            }
        }
    }
}

/// Tidies `times` after a drag (`settleTimes`): an end within `tolerance` of the file's end means "to the end";
/// vamps and marks in order.
pub fn settle_times(times: &mut Times, duration: f64, tolerance: f64) {
    if times.end.is_some_and(|end| duration > 0.0 && end >= duration - tolerance) {
        times.end = None;
    }
    times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
    times.marks.sort_by(f64::total_cmp);
}

/// Adds a mark at `pos`, or removes the one within `near` seconds of it; sorted (`toggleMark`).
pub fn toggle_mark(marks: &[f64], pos: f64, near: f64) -> Vec<f64> {
    let mut next: Vec<f64> = match marks.iter().position(|mark| (mark - pos).abs() <= near) {
        Some(hit) => marks.iter().enumerate().filter(|(i, _)| *i != hit).map(|(_, &mark)| mark).collect(),
        None => marks.iter().copied().chain([pos]).collect(),
    };
    next.sort_by(f64::total_cmp);
    next
}

/// How a curve shapes a fade: the share of the way at a position, and in dB between `floor` (a gain) and 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    curve: FadeCurve,
    /// `None`: linear in gain.
    floor: Option<f64>,
}

fn ease_in(t: f64) -> f64 {
    t * t
}

fn ease_out(t: f64) -> f64 {
    t * (2.0 - t)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

impl Shape {
    /// The curve's gains with fades in dB running from the show minimum `floor_db` (`fadeGains`).
    pub fn new(curve: FadeCurve, floor_db: f64) -> Self {
        let in_db = matches!(
            curve,
            FadeCurve::Decibel
                | FadeCurve::DecibelS
                | FadeCurve::DecibelSlowTop
                | FadeCurve::DecibelSlowBottom
        );
        let floor = in_db.then(|| 10f64.powf(floor_db.clamp(-120.0, -6.0) / 20.0));
        Self { curve, floor }
    }

    /// Share of the way at `t` (0…1) of a fade going up (`rising`) or down, as the engine's shapes.
    fn share(self, t: f64, rising: bool) -> f64 {
        match self.curve {
            FadeCurve::Decibel | FadeCurve::Linear => t,
            FadeCurve::DecibelS | FadeCurve::SCurve => smooth(t),
            FadeCurve::DecibelSlowTop => {
                if rising {
                    ease_out(t)
                } else {
                    ease_in(t)
                }
            }
            FadeCurve::DecibelSlowBottom => {
                if rising {
                    ease_in(t)
                } else {
                    ease_out(t)
                }
            }
        }
    }

    /// Gain at `t` of a fade-in.
    pub fn fade_in(self, t: f64) -> f64 {
        match self.floor {
            Some(_) if t <= 0.0 => 0.0,
            Some(floor) => floor.powf(1.0 - self.share(t, true)),
            None => self.share(t, true),
        }
    }

    /// Gain at `t` of a fade-out.
    pub fn fade_out(self, t: f64) -> f64 {
        match self.floor {
            Some(_) if t >= 1.0 => 0.0,
            Some(floor) => floor.powf(self.share(t, false)),
            None => 1.0 - self.share(t, false),
        }
    }
}

/// A stretch of a fade: from and to (seconds) and whether it falls (`FadeSegment`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadeSegment {
    pub from: f64,
    pub to: f64,
    pub falling: bool,
    pub shape: Shape,
}

impl FadeSegment {
    /// The gain (0…1) at `pos` (0…1) in it.
    pub fn gain(&self, pos: f64) -> f64 {
        if self.falling { self.shape.fade_out(pos) } else { self.shape.fade_in(pos) }
    }
}

/// The fade-in and the end fade over start–`end` as gain curves, shaped as the engine shapes them; fades in dB run
/// from the show minimum `floor_db` (`fadeSegments`).
pub fn fade_segments(times: &Times, end: f64, floor_db: f64) -> Vec<FadeSegment> {
    let length = end - times.start;
    if length <= 0.0 {
        return Vec::new();
    }
    let shape = Shape::new(times.curve, floor_db);
    let mut parts = Vec::new();
    let fade_in = times.fade_in.min(length);
    if fade_in > 0.0 {
        parts.push(FadeSegment { from: times.start, to: times.start + fade_in, falling: false, shape });
    }
    let fade_out = if times.end_fade { times.fade_out.min(length) } else { 0.0 };
    if fade_out > 0.0 {
        parts.push(FadeSegment { from: end - fade_out, to: end, falling: true, shape });
    }
    parts
}

/// Peaks spread evenly over `from`–`to` seconds (`Stretch`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    pub from: f64,
    pub to: f64,
    pub peaks: Vec<f32>,
}

/// Loudest peak of `stretch` between two times; between two peaks (zoomed in further than they reach) interpolated
/// (`levelOf`).
pub fn level_of(stretch: &Stretch, since: f64, until: f64) -> f64 {
    let peaks = &stretch.peaks;
    let length = stretch.to - stretch.from;
    if peaks.is_empty() || length <= 0.0 {
        return 0.0;
    }
    let per_sec = peaks.len() as f64 / length;
    let first = (since - stretch.from) * per_sec;
    let last = (until - stretch.from) * per_sec;
    if last - first >= 1.0 {
        let from = first.floor().max(0.0) as usize;
        let to = (last.ceil().max(0.0) as usize).min(peaks.len());
        return peaks
            .get(from..to)
            .map_or(0.0, |slice| slice.iter().fold(0f32, |peak, &p| peak.max(p)) as f64);
    }
    let last_index = (peaks.len() - 1) as f64;
    let pos = ((first + last) / 2.0 - 0.5).clamp(0.0, last_index);
    let below = pos.floor() as usize;
    let above = (below + 1).min(peaks.len() - 1);
    let (low, high) = (peaks[below] as f64, peaks[above] as f64);
    low + (high - low) * (pos - below as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times() -> Times {
        Times {
            start: 1.0,
            end: Some(9.0),
            vamps: vec![Vamp { start: 2.0, end: 3.0 }],
            marks: vec![4.0, 5.0],
            fade_in: 0.0,
            fade_out: 2.0,
            end_fade: false,
            curve: FadeCurve::Linear,
        }
    }

    #[test]
    fn handles_never_cross() {
        let mut t = times();
        drag_handle(&mut t, Handle::Start, 20.0, 10.0);
        assert!((t.start - 8.99).abs() < 1e-9);
        drag_handle(&mut t, Handle::End, 0.0, 10.0);
        assert!((t.end.unwrap() - 9.0).abs() < 1e-9);
        drag_handle(&mut t, Handle::VampStart(0), 5.0, 10.0);
        assert!((t.vamps[0].start - 2.99).abs() < 1e-9);
        drag_handle(&mut t, Handle::VampEnd(0), 0.0, 10.0);
        assert!((t.vamps[0].end - 3.0).abs() < 1e-9);
        drag_handle(&mut t, Handle::Mark(1), 0.5, 10.0);
        assert_eq!(t.marks, vec![4.0, 0.5]);
        // An index that is gone is left alone.
        drag_handle(&mut t, Handle::Mark(7), 0.5, 10.0);
    }

    #[test]
    fn fade_handles_measure_from_the_edges() {
        let mut t = times();
        t.start = 1.0;
        drag_handle(&mut t, Handle::FadeIn, 3.2345, 10.0);
        assert_eq!(t.fade_in, 2.235);
        drag_handle(&mut t, Handle::FadeIn, 0.0, 10.0);
        assert_eq!(t.fade_in, 0.0);
        drag_handle(&mut t, Handle::FadeOut, 6.0, 10.0);
        assert_eq!(t.fade_out, 3.0);
        drag_handle(&mut t, Handle::FadeOut, 12.0, 10.0);
        assert_eq!(t.fade_out, 0.0);
    }

    #[test]
    fn settling_sorts_and_reaches_the_end() {
        let mut t = times();
        t.end = Some(9.997);
        t.marks = vec![5.0, 2.0];
        t.vamps = vec![Vamp { start: 6.0, end: 7.0 }, Vamp { start: 2.0, end: 3.0 }];
        settle_times(&mut t, 10.01, 0.005);
        assert_eq!(t.end, Some(9.997));
        settle_times(&mut t, 9.999, 0.005);
        assert_eq!(t.end, None);
        assert_eq!(t.marks, vec![2.0, 5.0]);
        assert_eq!(t.vamps[0].start, 2.0);
    }

    #[test]
    fn a_double_click_adds_or_removes_a_mark() {
        assert_eq!(toggle_mark(&[1.0, 3.0], 2.0, 0.1), vec![1.0, 2.0, 3.0]);
        assert_eq!(toggle_mark(&[1.0, 3.0], 3.05, 0.1), vec![1.0]);
    }

    #[test]
    fn fades_follow_the_curve() {
        let mut t = times();
        t.fade_in = 2.0;
        t.end_fade = true;
        let parts = fade_segments(&t, 9.0, -60.0);
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].from, parts[0].to), (1.0, 3.0));
        assert_eq!((parts[1].from, parts[1].to), (7.0, 9.0));
        assert_eq!(parts[0].gain(0.5), 0.5);
        assert_eq!(parts[1].gain(0.25), 0.75);
        // In dB: silence at the far end, the show minimum just inside it.
        t.curve = FadeCurve::Decibel;
        let parts = fade_segments(&t, 9.0, -60.0);
        assert_eq!(parts[0].gain(0.0), 0.0);
        assert!((parts[0].gain(1e-9) - 0.001).abs() < 1e-6);
        assert!((parts[0].gain(0.5) - 10f64.powf(-1.5)).abs() < 1e-9);
        assert_eq!(parts[1].gain(1.0), 0.0);
        // Nothing to fade over an empty range; fades are cut to the range.
        assert!(fade_segments(&t, 1.0, -60.0).is_empty());
        t.fade_in = 20.0;
        assert_eq!(fade_segments(&t, 9.0, -60.0)[0].to, 9.0);
    }

    #[test]
    fn levels_take_the_loudest_or_interpolate() {
        let stretch = Stretch { from: 0.0, to: 4.0, peaks: vec![0.1, 0.5, 0.2, 0.8] };
        assert_eq!(level_of(&stretch, 0.0, 2.0), 0.5);
        assert_eq!(level_of(&stretch, 2.0, 4.0), 0.800000011920929);
        // Between the middles of the first two peaks.
        assert!((level_of(&stretch, 0.9, 1.1) - 0.3).abs() < 1e-6);
        assert_eq!(level_of(&Stretch::default(), 0.0, 1.0), 0.0);
        // Beyond the stretch: the nearest peak.
        assert!((level_of(&stretch, 9.0, 9.1) - 0.8).abs() < 1e-6);
    }
}
