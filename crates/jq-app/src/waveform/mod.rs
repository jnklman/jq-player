//! Positions of a sound cue (or a playlist item) on its waveform, shared by the inspector's small waveform and the waveform dialog: what
//! dragging a handle or double-clicking does, the fade envelope, the loudest peak under a stretch of time, the ruler,
//! trimming silence. The peaks themselves come from [`peaks`]; the inspector's waveform is [`view`], the waveform
//! dialog's zoomable one [`timeline`] and what is selected on it [`selection`] (the dialog: `crate::dialogs::waveform`).

pub mod parts;
pub mod peaks;
pub mod selection;
pub mod timeline;
pub mod view;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, CursorStyle, Div, ElementId, MouseButton, MouseDownEvent, Role, SharedString, TestSupportExt,
};
use jq_show::{FadeCurve, Part, PlaylistCue, SoundCue, Vamp};

use crate::theme::space;
use crate::widgets::{Tip, TipExt};

/// Shortest start–end and vamp, so the edges never cross.
const MIN_LENGTH: f64 = 0.01;

/// The positions in a cue and the fades over them, with the parts of the file it plays (which make its cue time); a
/// drag edits a copy.
#[derive(Clone, Debug, PartialEq)]
pub struct Times {
    pub parts: Vec<Part>,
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
            parts: sound.parts.clone(),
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

    /// Writes them into `sound`.
    pub fn apply_to(&self, sound: &mut SoundCue) {
        sound.parts = self.parts.clone();
        sound.start = self.start;
        sound.end = self.end;
        sound.vamps = self.vamps.clone();
        sound.marks = self.marks.clone();
        sound.fade_in = self.fade_in;
        sound.fade_out = self.fade_out;
        sound.end_fade = self.end_fade;
        sound.curve = self.curve;
    }

    /// Writes them into item `index` of `playlist`, as edited from `initial`: its parts, start and end; a fade
    /// changed becomes the item's own, one left as it was stays the playlist's if it was. An item has no vamps, marks,
    /// end fade or curve of its own: those are left out.
    pub fn apply_to_item(&self, initial: &Times, playlist: &mut PlaylistCue, index: usize) {
        let Some(mut sound) = playlist.item(index) else { return };
        self.apply_to(&mut sound);
        playlist.set_item_parts(index, &sound);
        let own = &mut playlist.items[index].overrides;
        if self.fade_in != initial.fade_in {
            own.fade_in = Some(self.fade_in);
        }
        if self.fade_out != initial.fade_out {
            own.fade_out = Some(self.fade_out);
        }
    }

    /// Start, end, vamps and marks are the same.
    pub fn same_positions(&self, other: &Self) -> bool {
        self.start == other.start
            && self.end == other.end
            && self.vamps == other.vamps
            && self.marks == other.marks
    }
}

/// A draggable handle on the waveform. The fades' handles are the waveform dialog's.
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

/// Moves `handle` of `times` to `pos` seconds in a file `duration` long.
pub fn drag_handle(times: &mut Times, handle: Handle, pos: f64, duration: f64) {
    let last = times.end.unwrap_or(duration).min(duration);
    match handle {
        Handle::Start => times.start = pos.min(last - MIN_LENGTH).max(0.0),
        Handle::End => times.end = Some(pos.max(times.start + MIN_LENGTH)),
        Handle::FadeIn => times.fade_in = ms((pos.min(last) - times.start).max(0.0)),
        Handle::FadeOut => times.fade_out = ms((last - pos.max(times.start)).max(0.0)),
        Handle::VampStart(i) => {
            if let Some(vamp) = times.vamps.get_mut(i) {
                vamp.start = pos.min(vamp.end - MIN_LENGTH).max(0.0);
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

/// Where `handle` of `times` is, in seconds of a file `duration` long (where [`drag_handle`] puts it).
pub fn handle_time(times: &Times, handle: Handle, duration: f64) -> f64 {
    let last = times.end.unwrap_or(duration).min(duration);
    match handle {
        Handle::Start => times.start,
        Handle::End => last,
        Handle::FadeIn => times.start + times.fade_in,
        Handle::FadeOut => last - times.fade_out,
        Handle::VampStart(i) => times.vamps.get(i).map_or(0.0, |vamp| vamp.start),
        Handle::VampEnd(i) => times.vamps.get(i).map_or(0.0, |vamp| vamp.end),
        Handle::Mark(i) => times.marks.get(i).copied().unwrap_or(0.0),
    }
}

/// Tidies `times` after a drag: an end within `tolerance` of the file's end means "to the end"; vamps and marks in
/// order.
pub fn settle_times(times: &mut Times, duration: f64, tolerance: f64) {
    if times.end.is_some_and(|end| duration > 0.0 && end >= duration - tolerance) {
        times.end = None;
    }
    times.vamps.sort_by(|left, right| left.start.total_cmp(&right.start));
    times.marks.sort_by(f64::total_cmp);
}

/// Adds a mark at `pos`, or removes the one within `near` seconds of it; sorted.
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
    /// The curve's gains with fades in dB running from the show minimum `floor_db`.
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

/// Where a file is audible (from its peaks); `end: None` to the file's end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Audible {
    pub start: f64,
    pub end: Option<f64>,
}

/// Which edge trimming moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// The start (or end) of `times` moved onto where the file becomes audible (or falls silent), to the millisecond
/// outwards so nothing audible is cut; an end audible to the file's end is "to the end". Start and end never cross.
pub fn trim_times(times: &Times, edge: Edge, audible: Audible, duration: f64) -> Times {
    let mut next = times.clone();
    match edge {
        Edge::Start => {
            let last = times.end.unwrap_or(duration).min(duration);
            next.start = ((audible.start * 1000.0).floor() / 1000.0).min(last - MIN_LENGTH).max(0.0);
        }
        Edge::End => {
            next.end = audible.end.map(|end| ((end * 1000.0).ceil() / 1000.0).max(times.start + MIN_LENGTH));
        }
    }
    next
}

/// Ruler steps in seconds; the first that leaves enough room between labels is used.
const STEPS: [f64; 18] = [
    0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0,
    3600.0,
];

/// The ruler's step and marks in the visible part (`from`–`to` px of content `px_per_sec` wide per second).
pub fn ruler_ticks(px_per_sec: f64, from: f64, to: f64) -> (f64, Vec<f64>) {
    if px_per_sec <= 0.0 {
        return (1.0, Vec::new());
    }
    let step = STEPS.iter().copied().find(|step| step * px_per_sec >= 80.0).unwrap_or(STEPS[STEPS.len() - 1]);
    let first = (from / px_per_sec / step).floor().max(0.0) as i64;
    let last = (to / px_per_sec / step).ceil() as i64;
    (step, (first..=last).map(|i| i as f64 * step).collect())
}

/// A ruler label with as many decimals as the step needs: "12", "1:05,5", "0,25" (a point in English).
pub fn ruler_label(secs: f64, step: f64) -> String {
    let digits = if step < 0.1 {
        2
    } else if step < 1.0 {
        1
    } else {
        0
    };
    let total = (secs * 100.0).round() / 100.0;
    let minutes = (total / 60.0).floor();
    let rest = crate::format::number(total - minutes * 60.0, Some(digits));
    if minutes > 0.0 {
        let width = if digits > 0 { 3 + digits } else { 2 };
        format!("{minutes}:{rest:0>width$}")
    } else {
        rest
    }
}

/// A stretch of a fade: from and to (seconds) and whether it falls.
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

/// The fade-in and the end fade over start–`end` as gain curves, shaped as the engine shapes them; fades in dB run from
/// the show minimum `floor_db`.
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

/// Peaks spread evenly over `from`–`to` seconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stretch {
    pub from: f64,
    pub to: f64,
    pub peaks: Vec<f32>,
}

/// Loudest peak of `stretch` between two times; between two peaks (zoomed in further than they reach) interpolated.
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

/// `place` (as high as the waveform, its left edge at the position) as a handle to drag sideways, `space(3)` wide around
/// the position; `grab` is called when it is pressed, with where.
fn grip(
    place: Div,
    id: ElementId,
    tip: String,
    label: String,
    grab: impl Fn(&MouseDownEvent, &mut App) + 'static,
) -> impl IntoElement + ParentElement + Styled {
    place
        .id(id)
        .ml(-space(1.5))
        .w(space(3.0))
        .cursor(CursorStyle::ResizeLeftRight)
        .touch_drag()
        .role(Role::Button)
        .aria_label(SharedString::from(label))
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
            // A double-click goes on to the waveform: on a mark it removes the mark.
            if e.click_count < 2 {
                cx.stop_propagation();
                grab(e, cx);
            }
        })
        .with_tip(Tip::new(tip))
        .test_support()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times() -> Times {
        Times {
            parts: Vec::new(),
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

    /// An item takes its parts, start and end, and as its own only the fades that changed.
    #[test]
    fn an_item_takes_what_it_has() {
        let mut list = PlaylistCue { fade_in: 1.0, fade_out: 3.0, ..PlaylistCue::new(vec!["a.wav".into()]) };
        let initial = Times::of(&list.item(0).unwrap());
        let mut edited =
            Times { parts: vec![Part::file(2.0, 8.0)], start: 1.5, end: Some(5.0), ..initial.clone() };
        edited.fade_out = 0.5;
        edited.apply_to_item(&initial, &mut list, 0);
        let item = &list.items[0];
        assert_eq!(item.parts, [Part::file(2.0, 8.0)]);
        assert_eq!((item.overrides.start, item.overrides.end), (1.5, Some(5.0)));
        assert_eq!(
            (item.overrides.fade_in, item.overrides.fade_out),
            (None, Some(0.5)),
            "the playlist's fade-in"
        );
        edited.apply_to_item(&initial, &mut list, 7);
        assert_eq!(list.items.len(), 1, "no item there");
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
        // Nor before the file where the other edge is closer to its start than the shortest length.
        let mut t = Times { end: None, vamps: vec![Vamp { start: 0.0, end: 0.004 }], ..times() };
        drag_handle(&mut t, Handle::Start, 0.002, 0.005);
        drag_handle(&mut t, Handle::VampStart(0), 0.002, 0.005);
        assert_eq!((t.start, t.vamps[0].start), (0.0, 0.0));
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
    fn trimming_moves_outwards_to_the_millisecond() {
        let t = times();
        let audible = Audible { start: 1.23456, end: Some(7.65432) };
        assert_eq!(trim_times(&t, Edge::Start, audible, 10.0).start, 1.234);
        assert_eq!(trim_times(&t, Edge::End, audible, 10.0).end, Some(7.655));
        assert_eq!(trim_times(&t, Edge::End, Audible { end: None, ..audible }, 10.0).end, None);
        // Never past the other edge.
        assert!(
            (trim_times(&t, Edge::Start, Audible { start: 9.5, end: None }, 10.0).start - 8.99).abs() < 1e-9
        );
        assert!(
            (trim_times(&t, Edge::End, Audible { start: 0.0, end: Some(0.5) }, 10.0).end.unwrap() - 1.01)
                .abs()
                < 1e-9
        );
    }

    #[test]
    fn the_ruler_leaves_room_between_labels() {
        let (step, ticks) = ruler_ticks(10.0, 0.0, 400.0);
        assert_eq!(step, 10.0);
        assert_eq!(ticks, vec![0.0, 10.0, 20.0, 30.0, 40.0]);
        let (step, ticks) = ruler_ticks(1000.0, 5000.0, 5100.0);
        assert_eq!(step, 0.1);
        assert_eq!(ticks.len(), 2, "5.0 and 5.1 s");
        assert!((ticks[0] - 5.0).abs() < 1e-9);
        // Twelve hours in 1000 px.
        assert_eq!(ruler_ticks(1000.0 / 43_200.0, 0.0, 1000.0).0, 3600.0);
        assert_eq!(ruler_ticks(0.0, 0.0, 10.0).1, Vec::<f64>::new());
        // In either language's decimal sign.
        let label = |secs, step| ruler_label(secs, step).replace(',', ".");
        assert_eq!(label(12.0, 1.0), "12");
        assert_eq!(label(65.5, 0.5), "1:05.5");
        assert_eq!(label(0.25, 0.05), "0.25");
        assert_eq!(label(125.0, 5.0), "2:05");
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
