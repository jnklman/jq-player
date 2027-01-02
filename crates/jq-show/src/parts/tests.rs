use super::*;
use crate::model::{Cue, GroupCue, PositionCue, PreviousKeyword, Show, show_file_json};

const FILE: f64 = 100.0;

fn cue(parts: Vec<Part>) -> SoundCue {
    SoundCue { parts, ..SoundCue::new("a.wav") }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[track_caller]
fn assert_times(found: &[f64], expected: &[f64]) {
    assert!(
        found.len() == expected.len() && found.iter().zip(expected).all(|(a, b)| close(*a, *b)),
        "{found:?} != {expected:?}"
    );
}

/// What is heard: passes that join without a fade merged, as (at, from, len, gain, before, after).
fn heard(s: &SoundCue) -> Vec<(f64, Option<f64>, f64, f64, f64, f64)> {
    let mut out: Vec<(f64, Option<f64>, f64, f64, f64, f64)> = Vec::new();
    for p in s.resolve(FILE) {
        if let Some(last) = out.last_mut() {
            let continuous = match (last.1, p.from) {
                (Some(a), Some(b)) => close(a + last.2, b),
                (None, None) => true,
                _ => false,
            };
            if continuous && last.3 == p.gain_db && p.before == 0.0 && p.after == 0.0 {
                last.2 += p.len;
                continue;
            }
        }
        out.push((p.at, p.from, p.len, p.gain_db, p.before, p.after));
    }
    out
}

#[test]
fn parts_are_stored_as_the_spec_shows_them() {
    let json = r#"[
        { "from": 0, "to": 16 },
        { "from": 24, "to": 32, "times": 2 },
        { "from": 32, "to": 40, "gain_db": -8, "fade": 1.5, "fade_before": 1.0 },
        { "silence": 1.5 },
        { "silence": 0.5, "fade": 0.2 }
    ]"#;
    let parts: Vec<Part> = serde_json::from_str(json).unwrap();
    assert_eq!(
        parts,
        [
            Part::file(0.0, 16.0),
            Part::file(24.0, 32.0).times(2),
            Part::file(32.0, 40.0).gain(-8.0).fade(Some(1.5), Some(1.0)),
            Part::silence(1.5),
            Part::silence(0.5).fade(Some(0.2), None),
        ]
    );
    // In the file, defaults are left out; the show reads back the same.
    let mut show = Show::default();
    show.cues.push(Cue::new(CueKind::Sound(cue(parts.clone()))));
    let file = String::from_utf8(show_file_json(&show)).unwrap();
    let value: serde_json::Value = serde_json::from_str(&file).unwrap();
    assert_eq!(
        value["cues"][0]["parts"],
        serde_json::json!([
            { "from": 0.0, "to": 16.0 },
            { "from": 24.0, "to": 32.0, "times": 2 },
            { "from": 32.0, "to": 40.0, "gain_db": -8.0, "fade": 1.5, "fade_before": 1.0 },
            { "silence": 1.5 },
            { "silence": 0.5, "fade": 0.2 }
        ])
    );
    let read: Show = serde_json::from_str(&file).unwrap();
    assert_eq!(read.cues, show.cues);
    // No parts: no field.
    let plain = Show { cues: vec![Cue::new(CueKind::Sound(cue(vec![])))], ..Show::default() };
    assert!(!String::from_utf8(show_file_json(&plain)).unwrap().contains("parts"));
}

#[test]
fn cue_time_lays_the_parts_end_to_end() {
    let s = cue(vec![Part::file(10.0, 14.0).times(2), Part::silence(1.0), Part::file(50.0, 52.0)]);
    assert!(close(s.cue_length(FILE), 11.0));
    assert_eq!(s.locate(5.0, FILE), Some(Place { part: 0, pass: 1, offset: 1.0, file: Some(11.0) }));
    assert_eq!(
        s.locate(4.0, FILE).map(|p| (p.part, p.pass)),
        Some((0, 1)),
        "a join belongs to the pass it starts"
    );
    assert_eq!(s.file_time(8.5, FILE), None, "silence");
    assert_eq!(s.file_time(9.5, FILE), Some(50.5));
    assert_eq!(s.file_time(11.0, FILE), Some(52.0), "the end belongs to the last pass");
    assert_eq!(s.file_time(12.0, FILE), None);
    assert_times(&s.cue_times(11.0, FILE), &[1.0, 5.0]);
    assert!(s.cue_times(20.0, FILE).is_empty());
    // A shorter file cuts the parts.
    assert!(close(s.cue_length(12.0), 5.0));
    assert!(close(s.cue_length(11.0), 3.0));
    // Without parts, cue time is file time.
    let plain = cue(vec![]);
    assert_eq!(
        (plain.cue_length(FILE), plain.file_time(3.0, FILE), plain.cue_times(3.0, FILE)),
        (FILE, Some(3.0), vec![3.0])
    );
    assert!(plain.locate(3.0, FILE).is_none() && plain.resolve(FILE).is_empty());
}

#[test]
fn one_pass_plays_from_the_start_to_the_end_as_far_as_the_file_goes() {
    let range = |start: f64, end: Option<f64>| {
        let cue = SoundCue { start, end, ..cue(vec![]) };
        (cue.end_secs(10.0), cue.range_secs(10.0))
    };
    assert_eq!(range(0.0, None), (10.0, 10.0));
    assert_eq!(range(2.0, Some(5.0)), (5.0, 3.0));
    assert_eq!(range(2.0, Some(50.0)), (10.0, 8.0));
    assert_eq!(range(-1.0, Some(5.0)), (5.0, 5.0), "nothing lies before the file");
    assert_eq!(range(20.0, None), (10.0, 0.0));
}

fn fades(s: &SoundCue) -> Vec<(f64, f64, bool)> {
    s.resolve(FILE).iter().map(|p| (p.before, p.after, p.power)).collect()
}

#[test]
fn joins_get_their_defaults() {
    // Continuous at the same level: nothing; a jump: 5 ms before the split, linear.
    let s = cue(vec![Part::file(0.0, 4.0), Part::file(4.0, 8.0), Part::file(20.0, 24.0)]);
    assert_eq!(fades(&s), [(0.0, 0.0, false), (0.0, 0.0, false), (MIN_FADE, 0.0, false)]);
    // Continuous at another level: 0.3 s, the quieter side keeps its level.
    let s = cue(vec![Part::file(0.0, 4.0), Part::file(4.0, 8.0).gain(-6.0), Part::file(8.0, 12.0)]);
    assert_eq!(fades(&s)[1..], [(DEFAULT_LEVEL_FADE, 0.0, false), (0.0, DEFAULT_LEVEL_FADE, false)]);
    assert!(close(s.resolve(FILE)[1].gain(), 10f64.powf(-6.0 / 20.0)));
    // A fade of 0 keeps 5 ms; longer crossfades are equal power.
    let s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(10.0, 14.0).fade(Some(0.0), None),
        Part::file(30.0, 34.0).fade(Some(0.010), None),
        Part::file(50.0, 54.0).fade(Some(0.5), None),
    ]);
    assert_eq!(fades(&s)[1..], [(MIN_FADE, 0.0, false), (0.010, 0.0, false), (0.5, 0.0, true)]);
    // Silence is a jump on both sides; silence after silence joins without a fade.
    let s = cue(vec![Part::file(0.0, 4.0), Part::silence(1.0), Part::silence(1.0), Part::file(4.0, 8.0)]);
    assert_eq!(fades(&s)[1..], [(MIN_FADE, 0.0, false), (0.0, 0.0, false), (MIN_FADE, 0.0, false)]);
    let p = s.resolve(FILE);
    assert_eq!((p[1].from, p[1].gain_db, p[1].gain()), (None, 0.0, 1.0));
}

#[test]
fn given_fades_and_their_placement() {
    let s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(10.0, 14.0).fade(Some(1.5), Some(1.0)),
        Part::file(20.0, 24.0).fade(Some(1.0), Some(3.0)),
        Part::file(24.0, 28.0).gain(-3.0).fade(Some(1.0), Some(0.25)),
        // A given fade at a continuous join at the same level does nothing.
        Part::file(28.0, 32.0).gain(-3.0).fade(Some(1.0), None),
    ]);
    assert_eq!(fades(&s)[1..], [(1.0, 0.5, true), (1.0, 0.0, true), (0.25, 0.75, false), (0.0, 0.0, false)]);
}

#[test]
fn fades_in_one_pass_share_it() {
    let middle = |after: f64, before: f64| {
        let s = cue(vec![
            Part::file(0.0, 4.0),
            Part::file(4.0, 8.0).gain(-6.0).fade(Some(after), Some(0.0)),
            Part::file(8.0, 12.0).fade(Some(before), Some(before)),
        ]);
        let p = s.resolve(FILE);
        (p[1].after, p[2].before)
    };
    assert_eq!(middle(1.0, 2.0), (1.0, 2.0), "both fit");
    assert_eq!(middle(1.0, 5.0), (1.0, 3.0), "the longer one gives way");
    assert_eq!(middle(3.5, 1.5), (2.5, 1.5));
    assert_eq!(middle(3.0, 3.0), (2.0, 2.0), "half each");
}

#[test]
fn a_fade_is_set_within_the_room_beside_it() {
    // The middle part (4 s) fades out over its last 1.5 s.
    let start = || {
        cue(vec![
            Part::file(0.0, 4.0),
            Part::file(4.0, 8.0).gain(-6.0).fade(Some(1.0), Some(0.0)),
            Part::file(8.0, 12.0).fade(Some(1.5), Some(1.5)),
        ])
    };
    let of = |s: &SoundCue, i: usize| (s.parts[i].fade, s.parts[i].fade_before);
    let mut s = start();
    assert_eq!((s.fade_room(0, FILE), s.fade_room(1, FILE)), (None, Some((4.0, 2.5))));
    assert_eq!(s.fade_room(2, FILE), Some((3.0, 4.0)));
    s.set_part_fade(1, Some(6.0), Some(0.0), FILE);
    assert_eq!(of(&s, 1), (Some(2.5), Some(0.0)), "a longer fade ends where the next one begins");
    s.set_part_fade(2, Some(1.5), Some(1.5), FILE);
    assert_eq!(of(&s, 2), (Some(1.5), Some(1.5)), "the other one stays");
    // Placed by itself: this one goes before the split, the last one after it.
    let mut s = start();
    s.set_part_fade(1, Some(6.0), None, FILE);
    assert_eq!(of(&s, 1), (Some(4.0), None));
    s.set_part_fade(2, Some(9.0), None, FILE);
    assert_eq!(of(&s, 2), (Some(4.0), None));
    // Only shifted it keeps its length and stops at the next one.
    let mut s = start();
    s.set_part_fade(1, Some(3.0), Some(3.0), FILE);
    s.set_part_fade(1, Some(3.0), Some(0.0), FILE);
    assert_eq!(of(&s, 1), (Some(3.0), Some(0.5)));
}

#[test]
fn later_passes_of_a_repeat_join_with_5_ms() {
    let s = cue(vec![Part::file(0.0, 2.0), Part::file(10.0, 12.0).times(3).fade(Some(1.0), None)]);
    let p = s.resolve(FILE);
    assert_eq!(p.iter().map(|p| (p.part, p.pass)).collect::<Vec<_>>(), [(0, 0), (1, 0), (1, 1), (1, 2)]);
    assert_times(&p.iter().map(|p| p.at).collect::<Vec<_>>(), &[0.0, 2.0, 4.0, 6.0]);
    assert_eq!(fades(&s)[1..], [(1.0, 0.0, true), (MIN_FADE, 0.0, false), (MIN_FADE, 0.0, false)]);
}

#[test]
fn automatic_fades_stay_out_of_vamps() {
    let mut s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(10.0, 14.0).fade(Some(0.5), None),
        Part::file(20.0, 24.0).fade(Some(0.5), None),
        Part::file(30.0, 34.0).fade(Some(0.5), None),
        Part::file(40.0, 44.0).fade(Some(0.5), Some(0.1)),
    ]);
    // A vamp over the second part, another over the third and fourth.
    s.vamps = vec![Vamp { start: 4.0, end: 8.0 }, Vamp { start: 8.0, end: 16.0 }];
    assert_eq!(
        fades(&s)[1..],
        [
            (0.5, 0.0, true),                        // at a vamp's start: before
            (MIN_FADE / 2.0, MIN_FADE / 2.0, false), // two vamps meet: 5 ms centred
            (0.5, 0.0, true),                        // inside a vamp: as ever
            (0.1, 0.4, true),                        // placed by hand: as given
        ]
    );
    s.vamps = vec![Vamp { start: 4.0, end: 12.0 }];
    assert_eq!(fades(&s)[3], (0.0, 0.5, true), "at a vamp's end: after");
}

#[test]
fn the_level_follows_level_fades_even_in_db() {
    let s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(4.0, 8.0).gain(-6.0).fade(Some(1.0), Some(0.5)),
        Part::file(20.0, 24.0).gain(-12.0),
    ]);
    let p = s.resolve(FILE);
    let at = |t: f64| level_at(&p, t).unwrap();
    assert!(close(at(1.0), 0.0));
    assert!(close(at(3.5), 0.0), "where the fade begins");
    assert!(close(at(4.0), -3.0), "half way, in dB");
    assert!(close(at(4.25), -4.5));
    assert!(close(at(6.0), -6.0));
    // A crossfade changes no level.
    assert!(close(at(7.999), -6.0));
    assert!(close(at(8.0), -12.0));
    assert!(close(at(12.0), -12.0), "the cue's end: its last pass");
    assert_eq!(level_at(&p, 13.0), None);
}

#[test]
fn the_join_into_a_part() {
    let s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(4.0, 8.0),
        Part::file(8.0, 12.0).gain(-6.0),
        Part::file(20.0, 24.0).fade(Some(0.5), None),
    ]);
    assert_eq!(s.join_into(0, FILE), None, "the first part");
    assert_eq!(s.join_into(1, FILE).map(|j| j.0), Some(Join::Same));
    let (join, pass) = s.join_into(2, FILE).unwrap();
    assert_eq!((join, pass.before, pass.after), (Join::Level, DEFAULT_LEVEL_FADE, 0.0));
    let (join, pass) = s.join_into(3, FILE).unwrap();
    assert_eq!((join, pass.at, pass.before), (Join::Jump, 12.0, 0.5));
    assert_eq!(s.join_into(9, FILE), None);
}

#[test]
fn a_fade_shifted_into_a_vamp_is_found() {
    let mut s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(10.0, 14.0).fade(Some(1.0), Some(1.0)),
        Part::file(20.0, 24.0).fade(Some(1.0), None),
        Part::file(30.0, 34.0).fade(Some(1.0), Some(0.0)),
    ]);
    // A vamp over the first part: the fade shifted before the split lies in it.
    s.vamps = vec![Vamp { start: 0.0, end: 4.0 }];
    assert_eq!(s.fades_in_vamps(FILE), [1]);
    // Over the third: the automatic one stays out, the one after its end too.
    s.vamps = vec![Vamp { start: 8.0, end: 12.0 }];
    assert_eq!(s.fades_in_vamps(FILE), Vec::<usize>::new());
    // Over the second and third: the fade into the third is not shifted, that into the fourth lies after the vamp.
    s.vamps = vec![Vamp { start: 4.0, end: 12.0 }];
    assert_eq!(s.fades_in_vamps(FILE), Vec::<usize>::new());
    s.vamps = vec![Vamp { start: 2.0, end: 16.0 }];
    assert_eq!(s.fades_in_vamps(FILE), [1, 3]);
}

#[test]
fn a_shorter_file_cuts_the_passes() {
    let s = cue(vec![Part::file(0.0, 4.0), Part::file(8.0, 12.0), Part::file(20.0, 24.0)]);
    let p = s.resolve(10.0);
    assert_eq!(p.len(), 2, "a pass of no length is left out");
    assert_eq!((p[1].from, p[1].len), (Some(8.0), 2.0));
}

#[test]
fn the_first_cut_takes_start_to_end() {
    let mut s = SoundCue { start: 10.0, end: Some(30.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([5.0, 10.0, 20.0, 30.0, 40.0]);
    s.vamps = vec![Vamp { start: 12.0, end: 16.0 }, Vamp { start: 35.0, end: 38.0 }];
    let remap = s.first_cut(FILE);
    assert_eq!(s.parts, [Part::file(10.0, 30.0)]);
    assert_eq!((s.start, s.end), (0.0, None));
    assert_times(&s.jump_marks(), &[0.0, 10.0, 20.0]);
    assert_eq!(s.vamps, [Vamp { start: 2.0, end: 6.0 }]);
    assert_eq!((remap.place(15.0), remap.place(5.0)), (Some(5.0), None));
    // Again: nothing.
    let again = s.clone();
    assert_eq!(s.first_cut(FILE), Remap::identity());
    assert_eq!(s, again);
    // Without a known end, no cut.
    let mut unknown = SoundCue::new("a.wav");
    assert_eq!(unknown.first_cut(f64::INFINITY), Remap::identity());
    assert!(unknown.parts.is_empty());
}

#[test]
fn a_split_changes_nothing_heard() {
    let mut s = SoundCue::new("a.wav");
    s.marks = Mark::jumps([3.0, 60.0]);
    s.vamps = vec![Vamp { start: 2.0, end: 70.0 }];
    let before = (
        heard(&{
            let mut cut = s.clone();
            cut.first_cut(FILE);
            cut
        }),
        s.marks.clone(),
        s.vamps.clone(),
    );
    let remap = s.split_part_at(50.0, FILE);
    assert_eq!(s.parts, [Part::file(0.0, 50.0), Part::file(50.0, 100.0)]);
    assert_eq!((heard(&s), s.marks.clone(), s.vamps.clone()), before);
    assert_eq!(remap.place(42.0), Some(42.0));
    // At a join between parts: nothing.
    let same = s.clone();
    s.split_part_at(50.0, FILE);
    assert_eq!(s, same);
}

#[test]
fn a_split_keeps_the_fade_with_the_first_part_and_the_level_with_both() {
    let mut s = cue(vec![Part::file(0.0, 4.0), Part::file(10.0, 20.0).gain(-4.0).fade(Some(1.0), Some(0.5))]);
    let before = heard(&s);
    s.split_part_at(7.0, FILE);
    assert_eq!(
        s.parts[1..],
        [Part::file(10.0, 13.0).gain(-4.0).fade(Some(1.0), Some(0.5)), Part::file(13.0, 20.0).gain(-4.0)]
    );
    assert_eq!(heard(&s), before);
    // Silence splits into silence.
    let mut s = cue(vec![Part::silence(4.0)]);
    s.split_part_at(1.0, FILE);
    assert_eq!(s.parts, [Part::silence(1.0), Part::silence(3.0)]);
}

#[test]
fn a_split_inside_a_repeat_keeps_the_passes_around_it() {
    let mut s = cue(vec![Part::file(10.0, 14.0).times(4).fade(Some(1.0), None)]);
    s.marks = Mark::jumps([1.0, 5.0, 9.0, 13.0]);
    let before = heard(&s);
    s.split_part_at(9.5, FILE);
    assert_eq!(
        s.parts,
        [
            Part::file(10.0, 14.0).times(2).fade(Some(1.0), None),
            Part::file(10.0, 11.5),
            Part::file(11.5, 14.0),
            Part::file(10.0, 14.0),
        ]
    );
    assert_eq!(heard(&s), before);
    assert_times(&s.jump_marks(), &[1.0, 5.0, 9.0, 13.0]);
    // At a join of two passes: the passes separate.
    let mut s = cue(vec![Part::file(10.0, 14.0).times(3)]);
    s.split_part_at(4.0, FILE);
    assert_eq!(s.parts, [Part::file(10.0, 14.0), Part::file(10.0, 14.0).times(2)]);
    // On the last pass, nothing comes after it.
    let mut s = cue(vec![Part::file(10.0, 14.0).times(2)]);
    s.split_part_at(5.0, FILE);
    assert_eq!(s.parts, [Part::file(10.0, 14.0), Part::file(10.0, 11.0), Part::file(11.0, 14.0)]);
}

#[test]
fn splits_at_all_marks() {
    let mut s = SoundCue { end: Some(40.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([10.0, 25.0, 50.0]);
    s.split_at_marks(FILE);
    assert_eq!(s.parts, [Part::file(0.0, 10.0), Part::file(10.0, 25.0), Part::file(25.0, 40.0)]);
    assert_times(&s.jump_marks(), &[10.0, 25.0]);
}

/// Parts of 10 s each: 0–10, 20–30, 40–50.
fn three() -> SoundCue {
    cue(vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0), Part::file(40.0, 50.0)])
}

#[test]
fn removing_closes_up_and_takes_marks_along() {
    let mut s = three();
    s.marks = Mark::jumps([5.0, 12.0, 25.0]);
    s.vamps =
        vec![Vamp { start: 2.0, end: 4.0 }, Vamp { start: 12.0, end: 14.0 }, Vamp { start: 21.0, end: 24.0 }];
    let remap = s.remove_part(1, FILE);
    assert_eq!(s.parts, [Part::file(0.0, 10.0), Part::file(40.0, 50.0)]);
    assert_times(&s.jump_marks(), &[5.0, 15.0]);
    assert_eq!(s.vamps, [Vamp { start: 2.0, end: 4.0 }, Vamp { start: 11.0, end: 14.0 }]);
    assert_eq!((remap.place(15.0), remap.place(25.0)), (None, Some(15.0)));
    assert_eq!(s.remove_part(7, FILE), Remap::identity());
}

#[test]
fn a_vamp_cut_through_keeps_the_part_with_its_start() {
    let mut s = three();
    s.vamps = vec![Vamp { start: 5.0, end: 25.0 }];
    s.remove_part(1, FILE);
    assert_eq!(s.vamps, [Vamp { start: 5.0, end: 10.0 }]);
    // Its start removed: gone.
    let mut s = three();
    s.vamps = vec![Vamp { start: 15.0, end: 25.0 }];
    s.remove_part(1, FILE);
    assert!(s.vamps.is_empty());
    // A vamp of a whole part moves with it.
    let mut s = three();
    s.vamps = vec![Vamp { start: 20.0, end: 30.0 }];
    s.remove_part(0, FILE);
    assert_eq!(s.vamps, [Vamp { start: 10.0, end: 20.0 }]);
}

#[test]
fn start_and_end_move_with_their_material() {
    let mut s = three();
    (s.start, s.end) = (15.0, Some(25.0));
    s.remove_part(0, FILE);
    assert_eq!((s.start, s.end), (5.0, Some(15.0)));
    // Their material removed: where what is left begins and ends.
    s.remove_part(0, FILE);
    assert_eq!((s.start, s.end), (0.0, Some(5.0)));
    let mut s = three();
    (s.start, s.end) = (15.0, Some(25.0));
    s.remove_part(1, FILE);
    assert_eq!((s.start, s.end), (10.0, Some(15.0)));
}

#[test]
fn silence_keeps_the_timing() {
    let mut s = three();
    s.parts[1] = s.parts[1].times(2).fade(Some(0.5), None);
    s.marks = Mark::jumps([5.0, 25.0, 35.0]);
    s.vamps = vec![Vamp { start: 20.0, end: 30.0 }];
    s.silence_part(1, FILE);
    assert_eq!(s.parts[1], Part::silence(20.0).fade(Some(0.5), None));
    assert_times(&s.jump_marks(), &[5.0, 35.0]);
    assert!(s.vamps.is_empty(), "its vamp went with its material");
    assert!(close(s.cue_length(FILE), 40.0));
}

#[test]
fn moving_a_part_takes_its_marks_and_vamps() {
    let mut s = three();
    s.marks = Mark::jumps([5.0, 25.0]);
    s.vamps = vec![Vamp { start: 20.0, end: 30.0 }];
    let remap = s.move_part(2, 0, FILE);
    assert_eq!(s.parts, [Part::file(40.0, 50.0), Part::file(0.0, 10.0), Part::file(20.0, 30.0)]);
    assert_times(&s.jump_marks(), &[5.0, 15.0]);
    assert_eq!(s.vamps, [Vamp { start: 0.0, end: 10.0 }]);
    assert_eq!((remap.place(25.0), remap.place(5.0)), (Some(5.0), Some(15.0)));
    s.move_part(0, 2, FILE);
    assert_eq!(s.parts, [Part::file(0.0, 10.0), Part::file(20.0, 30.0), Part::file(40.0, 50.0)]);
    assert_times(&s.jump_marks(), &[5.0, 25.0]);
    assert_eq!(s.vamps, [Vamp { start: 20.0, end: 30.0 }]);
}

#[test]
fn a_copy_brings_its_marks_but_no_vamp() {
    let mut s = three();
    s.marks = Mark::jumps([12.0, 25.0]);
    s.vamps = vec![Vamp { start: 10.0, end: 20.0 }];
    let remap = s.duplicate_part(1, FILE);
    assert_eq!(s.parts[1], s.parts[2]);
    assert_times(&s.jump_marks(), &[12.0, 22.0, 35.0]);
    assert_eq!(s.vamps, [Vamp { start: 10.0, end: 20.0 }]);
    assert_eq!(remap.place(12.0), Some(12.0));
    assert_times(&remap.copies(12.0), &[12.0, 22.0]);
}

#[test]
fn more_passes_bring_marks_fewer_take_them() {
    let mut s = three();
    s.marks = Mark::jumps([12.0, 25.0]);
    s.vamps = vec![Vamp { start: 10.0, end: 20.0 }];
    s.set_part_times(1, 3, FILE);
    assert_eq!(s.parts[1], Part::file(20.0, 30.0).times(3));
    assert_times(&s.jump_marks(), &[12.0, 22.0, 32.0, 45.0]);
    assert_eq!(s.vamps, [Vamp { start: 10.0, end: 20.0 }]);
    s.vamps.push(Vamp { start: 21.0, end: 29.0 });
    s.set_part_times(1, 1, FILE);
    assert_times(&s.jump_marks(), &[12.0, 25.0]);
    assert_eq!(s.vamps, [Vamp { start: 10.0, end: 20.0 }]);
    assert_eq!(s.set_part_times(1, 0, FILE), Remap::identity(), "at least once");
}

#[test]
fn trimming_an_edge_moves_what_follows() {
    let mut s = three();
    s.marks = Mark::jumps([11.0, 12.0, 17.0, 19.0, 25.0]);
    s.trim_part(1, 22.0, 28.0, FILE);
    assert_eq!(s.parts[1], Part::file(22.0, 28.0));
    assert_times(&s.jump_marks(), &[10.0, 15.0, 21.0]);
    // Longer again: the marks stay with their material (those cut off are gone).
    s.trim_part(1, 20.0, 30.0, FILE);
    assert_times(&s.jump_marks(), &[12.0, 17.0, 25.0]);
    // A silence gets its length.
    let mut s = cue(vec![Part::silence(2.0), Part::file(0.0, 4.0)]);
    s.marks = Mark::jumps([3.0]);
    s.trim_part(0, 0.0, 3.0, FILE);
    assert_eq!(s.parts[0], Part::silence(3.0));
    assert_times(&s.jump_marks(), &[4.0]);
    assert_eq!(s.trim_part(0, 3.0, 1.0, FILE), Remap::identity());
}

#[test]
fn level_and_fade_are_kept_in_range() {
    let mut s = three();
    s.set_part_gain(0, -80.0);
    s.set_part_gain(1, -8.0);
    s.set_part_gain(2, f64::NAN);
    assert_eq!([0, 1, 2].map(|i| s.parts[i].gain_db()), [PART_GAIN_MIN, -8.0, 0.0]);
    s.set_part_fade(1, Some(1.0), Some(2.0), FILE);
    assert_eq!((s.parts[1].fade, s.parts[1].fade_before), (Some(1.0), Some(1.0)));
    s.set_part_fade(1, Some(-1.0), None, FILE);
    assert_eq!((s.parts[1].fade, s.parts[1].fade_before), (Some(0.0), None));
    s.set_part_fade(1, None, None, FILE);
    assert_eq!(s.parts[1], Part::file(20.0, 30.0).gain(-8.0));
}

#[test]
fn inserting_a_range_of_the_file() {
    let mut s = three();
    s.marks = Mark::jumps([5.0, 15.0]);
    s.vamps = vec![Vamp { start: 12.0, end: 20.0 }];
    s.insert_part(15.0, 60.0, 62.0, FILE);
    assert_eq!(
        s.parts,
        [
            Part::file(0.0, 10.0),
            Part::file(20.0, 25.0),
            Part::file(60.0, 62.0),
            Part::file(25.0, 30.0),
            Part::file(40.0, 50.0),
        ]
    );
    assert_times(&s.jump_marks(), &[5.0, 17.0]);
    assert_eq!(s.vamps, [Vamp { start: 12.0, end: 15.0 }], "cut by the new material, it keeps its start");
    // At a join and at the end.
    s.insert_part(10.0, 0.0, 1.0, FILE);
    assert_eq!(s.parts[1], Part::file(0.0, 1.0));
    s.insert_part(s.cue_length(FILE), 70.0, 71.0, FILE);
    assert_eq!(s.parts.last(), Some(&Part::file(70.0, 71.0)));
    // Into a cue without parts: the first cut is made.
    let mut s = SoundCue { start: 10.0, ..SoundCue::new("a.wav") };
    s.insert_part(0.0, 0.0, 2.0, FILE);
    assert_eq!(s.parts, [Part::file(0.0, 2.0), Part::file(10.0, 100.0)]);
    // There `t` is counted before the cut.
    let mut s = SoundCue { start: 10.0, ..SoundCue::new("a.wav") };
    s.insert_part(30.0, 0.0, 2.0, FILE);
    assert_eq!(s.parts, [Part::file(10.0, 30.0), Part::file(0.0, 2.0), Part::file(30.0, 100.0)]);
}

#[test]
fn a_split_without_parts_counts_from_before_the_first_cut() {
    let mut s = SoundCue { start: 5.0, end: Some(25.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([10.0]);
    let remap = s.split_part_at(15.0, FILE);
    assert_eq!(s.parts, [Part::file(5.0, 15.0), Part::file(15.0, 25.0)]);
    assert_eq!((s.start, s.end, s.jump_marks()), (0.0, None, vec![5.0]));
    assert_eq!(remap.place(15.0), Some(10.0));
    // With parts: in cue time.
    s.split_part_at(2.0, FILE);
    assert_eq!(s.parts[..2], [Part::file(5.0, 7.0), Part::file(7.0, 15.0)]);
    // Outside start–end: only the cut.
    let mut s = SoundCue { start: 5.0, end: Some(25.0), ..SoundCue::new("a.wav") };
    s.split_part_at(30.0, FILE);
    assert_eq!(s.parts, [Part::file(5.0, 25.0)]);
}

#[test]
fn remaps_compose() {
    let mut s = three();
    let remap = s.remove_part(0, FILE).then(s.move_part(1, 0, FILE));
    assert_eq!(s.parts, [Part::file(40.0, 50.0), Part::file(20.0, 30.0)]);
    assert_eq!((remap.place(15.0), remap.place(5.0), remap.place(25.0)), (Some(15.0), None, Some(5.0)));
    assert_eq!(Remap::identity().place(3.0), Some(3.0));
}

#[test]
fn set_parts_on_a_cue_without_takes_start_and_end_in() {
    let mut s = SoundCue { start: 10.0, end: Some(30.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([5.0, 12.0, 40.0, 65.0]);
    s.vamps = vec![Vamp { start: 13.0, end: 15.0 }, Vamp { start: 80.0, end: 82.0 }];
    let remap =
        s.set_parts(vec![Part::file(10.0, 20.0).times(2), Part::silence(2.0), Part::file(60.0, 70.0)], FILE);
    assert_eq!((s.start, s.end), (0.0, None), "the parts play in full");
    assert_times(&s.jump_marks(), &[2.0, 12.0, 27.0]);
    assert_eq!(s.vamps, [Vamp { start: 3.0, end: 5.0 }], "only at its first place");
    assert_eq!(remap.place(12.0), Some(2.0));
    assert_times(&remap.copies(12.0), &[2.0, 12.0]);
    // As the first cut does it.
    let mut cut = SoundCue { start: 10.0, end: Some(30.0), ..SoundCue::new("a.wav") };
    let mut set = cut.clone();
    (cut.marks, cut.vamps) = (s.marks.clone(), s.vamps.clone());
    (set.marks, set.vamps) = (s.marks.clone(), s.vamps.clone());
    cut.first_cut(FILE);
    set.set_parts(vec![Part::file(10.0, 30.0)], FILE);
    assert_eq!(cut, set);
}

#[test]
fn set_parts_moves_positions_as_the_editor_does() {
    let mut edited = three();
    edited.marks = Mark::jumps([5.0, 25.0]);
    edited.vamps = vec![Vamp { start: 20.0, end: 30.0 }];
    (edited.start, edited.end) = (2.0, Some(28.0));
    let mut set = edited.clone();
    edited.remove_part(1, FILE);
    edited.move_part(1, 0, FILE);
    set.set_parts(vec![Part::file(40.0, 50.0), Part::file(0.0, 10.0)], FILE);
    assert_eq!(set, edited);
    assert_eq!((set.start, set.end), (12.0, Some(8.0)));
    assert_times(&set.jump_marks(), &[5.0, 15.0]);
    assert_eq!(set.vamps, [Vamp { start: 0.0, end: 10.0 }]);
    // Material that went: where what is left begins and ends.
    let mut s = three();
    (s.start, s.end) = (15.0, Some(25.0));
    s.set_parts(vec![Part::file(0.0, 10.0), Part::file(40.0, 50.0)], FILE);
    assert_eq!((s.start, s.end), (10.0, Some(15.0)));
    // And the same parts again: nothing moves.
    let before = set.clone();
    let remap = set.set_parts(set.parts.clone(), FILE);
    assert_eq!(set, before);
    assert_eq!((remap.place(15.0), remap.place(3.0)), (Some(15.0), Some(3.0)));
}

#[test]
fn set_parts_takes_marks_to_every_place_of_their_material() {
    let mut s = cue(vec![Part::file(10.0, 20.0), Part::file(40.0, 50.0)]);
    s.marks = Mark::jumps([5.0, 15.0]);
    s.set_parts(vec![Part::file(10.0, 20.0).times(2), Part::file(15.0, 50.0)], FILE);
    assert_times(&s.jump_marks(), &[5.0, 15.0, 20.0, 50.0]);
    // A repeat played once: its passes' marks all come to the one.
    let mut s = cue(vec![Part::file(10.0, 20.0).times(2)]);
    s.marks = Mark::jumps([3.0, 17.0]);
    let remap = s.set_parts(vec![Part::file(10.0, 20.0)], FILE);
    assert_times(&s.jump_marks(), &[3.0, 7.0]);
    assert_eq!((remap.place(3.0), remap.place(13.0)), (Some(3.0), Some(3.0)));
}

#[test]
fn set_parts_puts_a_vamp_where_it_plays_whole() {
    let vamped = || SoundCue { vamps: vec![Vamp { start: 12.0, end: 16.0 }], ..SoundCue::new("a.wav") };
    // Over a continuous join it stays together.
    let mut s = vamped();
    s.set_parts(vec![Part::file(10.0, 14.0), Part::file(14.0, 30.0)], FILE);
    assert_eq!(s.vamps, [Vamp { start: 2.0, end: 6.0 }]);
    // Played whole only later: there.
    let mut s = vamped();
    s.set_parts(vec![Part::file(10.0, 14.0), Part::file(50.0, 60.0), Part::file(10.0, 30.0)], FILE);
    assert_eq!(s.vamps, [Vamp { start: 16.0, end: 20.0 }]);
    // Nowhere whole: what stays together from its start.
    let mut s = vamped();
    s.set_parts(vec![Part::file(10.0, 14.0), Part::file(50.0, 60.0), Part::file(14.0, 30.0)], FILE);
    assert_eq!(s.vamps, [Vamp { start: 2.0, end: 4.0 }]);
    // Its start not played: gone.
    let mut s = vamped();
    s.set_parts(vec![Part::file(14.0, 30.0)], FILE);
    assert!(s.vamps.is_empty());
}

#[test]
fn set_parts_none_plays_the_file_from_where_the_cue_began() {
    let mut s = cue(vec![Part::file(10.0, 20.0), Part::file(40.0, 50.0)]);
    (s.start, s.end) = (2.0, Some(15.0));
    s.marks = Mark::jumps([5.0, 12.0]);
    s.vamps = vec![Vamp { start: 11.0, end: 13.0 }];
    let remap = s.set_parts(Vec::new(), FILE);
    assert!(s.parts.is_empty());
    assert_eq!((s.start, s.end), (12.0, Some(45.0)));
    assert_times(&s.jump_marks(), &[15.0, 42.0]);
    assert_eq!(s.vamps, [Vamp { start: 41.0, end: 43.0 }]);
    assert_eq!(remap.place(12.0), Some(42.0));
    // One part: the cue plays as before.
    let mut s = SoundCue { start: 10.0, end: Some(30.0), ..SoundCue::new("a.wav") };
    let before = s.clone();
    s.first_cut(FILE);
    s.set_parts(Vec::new(), FILE);
    assert_eq!(s, before);
    // An end at the file's end, or before the start: none.
    let mut s = cue(vec![Part::file(10.0, 100.0)]);
    s.set_parts(Vec::new(), FILE);
    assert_eq!((s.start, s.end), (10.0, None));
    let mut s = cue(vec![Part::file(40.0, 50.0), Part::file(10.0, 20.0)]);
    s.set_parts(Vec::new(), FILE);
    assert_eq!((s.start, s.end), (40.0, None));
    // Nothing to nothing.
    assert_eq!(SoundCue::new("a.wav").set_parts(Vec::new(), FILE), Remap::identity());
}

#[test]
fn what_an_edit_knows_comes_before_the_file() {
    // Two copies of a stretch, a vamp in the first: moving that one takes the vamp along…
    let mut moved = cue(vec![Part::file(20.0, 30.0), Part::file(20.0, 30.0), Part::file(40.0, 50.0)]);
    moved.vamps = vec![Vamp { start: 2.0, end: 4.0 }];
    moved.marks = Mark::jumps([5.0]);
    let mut set = moved.clone();
    moved.move_part(0, 1, FILE);
    assert_eq!(moved.vamps, [Vamp { start: 12.0, end: 14.0 }]);
    assert_times(&moved.jump_marks(), &[15.0]);
    // …while the same parts set as a list keep it at the first place of its material.
    set.set_parts(moved.parts.clone(), FILE);
    assert_eq!(set.parts, moved.parts);
    assert_eq!(set.vamps, [Vamp { start: 2.0, end: 4.0 }]);
    assert_times(&set.jump_marks(), &[5.0, 15.0]);
}

#[test]
fn position_cues_into_a_cue_and_those_that_moved() {
    let mut show = Show::default();
    let mut sound = three();
    sound.marks = Mark::jumps([5.0, 25.0]);
    let target = Cue::new(CueKind::Sound(sound.clone()));
    let id = target.id;
    let to = |to: PositionTo, targets: Targets| {
        Cue::new(CueKind::Position(PositionCue { targets, to, crossfade_ms: 20.0 }))
    };
    let previous = || Targets::Previous(PreviousKeyword::Previous);
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![target], ..GroupCue::default() }));
    let group_id = group.id;
    show.cues = vec![
        group,
        to(PositionTo::Absolute { secs: 25.0 }, previous()),
        to(PositionTo::Absolute { secs: 5.0 }, Targets::Cues(vec![id])),
        to(PositionTo::Mark { index: 2 }, Targets::Cues(vec![id])),
        to(PositionTo::Mark { index: 1 }, Targets::Cues(vec![group_id])),
        to(PositionTo::NextMark, Targets::Cues(vec![id])),
        to(PositionTo::Relative { secs: 2.0 }, Targets::Cues(vec![id])),
        to(PositionTo::Absolute { secs: 5.0 }, Targets::Cues(vec![CueId::new()])),
    ];
    let ids: Vec<CueId> = show.cues.iter().map(|cue| cue.id).collect();
    assert_eq!(position_cues_into(&show, id), ids[1..5]);
    // The first part goes: 25 s is now at 15 s, mark 2 is no more, mark 1 is another one.
    let before = sound.clone();
    let remap = sound.remove_part(0, FILE);
    assert_eq!(moved_position_cues(&show, id, &before, &sound, &remap), [ids[1], ids[2], ids[3], ids[4]]);
    // A split moves nothing.
    let mut split = before.clone();
    let remap = split.split_part_at(12.0, FILE);
    assert!(moved_position_cues(&show, id, &before, &split, &remap).is_empty());
}

#[test]
fn a_part_a_file_asks_to_play_billions_of_times_does_not_take_all_memory() {
    let sound = cue(vec![Part::file(0.0, 1.0).times(u32::MAX), Part::file(5.0, 6.0)]);
    let passes = sound.resolve(FILE);
    assert_eq!(passes.len(), MAX_PASSES as usize + 1);
    assert!(close(sound.cue_length(FILE), passes.last().unwrap().at + 1.0), "as long as it plays");
}

fn reversed(from: f64, to: f64) -> Part {
    Part::file(from, to).reversed(true)
}

#[test]
fn a_reversed_part_plays_from_its_end_to_its_start() {
    let s = cue(vec![Part::file(0.0, 10.0), reversed(20.0, 30.0).times(2)]);
    assert!(close(s.cue_length(FILE), 30.0));
    assert_eq!(s.file_time(10.0, FILE), Some(30.0));
    assert_eq!(s.file_time(12.0, FILE), Some(28.0));
    assert_eq!(s.file_time(30.0, FILE), Some(20.0));
    assert_times(&s.cue_times(28.0, FILE), &[12.0, 22.0]);
    assert_times(&s.cue_times(30.0, FILE), &[10.0, 20.0]);
    // Each pass jumps back to its end.
    assert_eq!(fades(&s), [(0.0, 0.0, false), (MIN_FADE, 0.0, false), (MIN_FADE, 0.0, false)]);
    // Only backwards after backwards does the file go on.
    let joins = |a: Part, b: Part| cue(vec![a, b]).join_into(1, FILE).map(|(join, _)| join);
    assert_eq!(joins(reversed(20.0, 30.0), reversed(10.0, 20.0)), Some(Join::Same));
    assert_eq!(joins(reversed(20.0, 30.0), reversed(10.0, 20.0).gain(-3.0)), Some(Join::Level));
    assert_eq!(joins(Part::file(20.0, 30.0), reversed(20.0, 30.0)), Some(Join::Jump));
    assert_eq!(joins(reversed(10.0, 20.0), reversed(20.0, 30.0)), Some(Join::Jump));
    // A shorter file cuts its beginning.
    assert_eq!(s.file_time(10.0, 25.0), Some(25.0));

    let json = serde_json::json!({ "from": 20.0, "to": 30.0, "reversed": true });
    assert_eq!(serde_json::from_value::<Part>(json).unwrap(), reversed(20.0, 30.0));
}

#[test]
fn a_split_and_a_trim_of_a_reversed_part_keep_its_material() {
    let mut s = cue(vec![reversed(20.0, 30.0).gain(-6.0)]);
    s.marks = Mark::jumps([2.0, 8.0]);
    s.split_part_at(4.0, FILE);
    assert_eq!(s.parts, [reversed(26.0, 30.0).gain(-6.0), reversed(20.0, 26.0).gain(-6.0)]);
    assert_eq!(s.join_into(1, FILE).unwrap().0, Join::Same);
    assert_times(&s.jump_marks(), &[2.0, 8.0]);
    // Its beginning is the end of its range.
    s.trim_part(0, 26.0, 29.0, FILE);
    assert_times(&s.jump_marks(), &[1.0, 7.0]);
    s.trim_part(0, 27.0, 29.0, FILE);
    assert_times(&s.jump_marks(), &[1.0, 6.0]);
}

#[test]
fn reversing_takes_marks_vamps_start_and_end_along() {
    let mut s = SoundCue { start: 10.0, end: Some(40.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([12.0, 20.0]);
    s.vamps = vec![Vamp { start: 15.0, end: 18.0 }];
    s.first_cut(FILE);
    let remap = s.reverse_parts(0..1, FILE);
    assert_eq!((&s.parts[..], s.start, s.end), (&[reversed(10.0, 40.0)][..], 0.0, None));
    assert_times(&s.jump_marks(), &[20.0, 28.0]);
    assert_eq!(s.vamps, [Vamp { start: 22.0, end: 25.0 }]);
    assert_eq!(remap.place(2.0), Some(28.0));

    // Start and end enclose the same; what is at a part's edge stays there.
    let mut s = cue(vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)]);
    (s.start, s.end) = (1.0, Some(7.0));
    s.marks = Mark::jumps([0.0, 4.0, 10.0]);
    s.vamps = vec![Vamp { start: 0.0, end: 10.0 }];
    s.reverse_parts(0..1, FILE);
    assert_eq!((s.start, s.end), (3.0, Some(9.0)));
    assert_times(&s.jump_marks(), &[0.0, 6.0, 10.0]);
    assert_eq!(s.vamps, [Vamp { start: 0.0, end: 10.0 }]);
    // Where they enclose more than is reversed, they stay.
    (s.start, s.end) = (4.0, None);
    s.reverse_parts(0..1, FILE);
    assert_eq!((s.start, s.end), (4.0, None));
}

#[test]
fn several_parts_are_reversed_as_one_and_back() {
    let mut s = cue(vec![
        Part::file(0.0, 4.0),
        Part::file(10.0, 12.0).times(2).fade(Some(0.5), None),
        Part::silence(1.0).fade(Some(0.4), Some(0.1)),
        reversed(30.0, 35.0).fade(None, Some(0.002)),
        Part::file(50.0, 60.0),
    ]);
    (s.start, s.end) = (5.0, Some(13.0));
    s.marks = Mark::jumps([1.0, 4.0, 4.5, 7.0, 9.0, 11.0, 20.0]);
    s.vamps = vec![Vamp { start: 9.5, end: 11.0 }, Vamp { start: 15.0, end: 17.0 }];
    let before = s.clone();
    s.reverse_parts(1..4, FILE);
    assert_eq!(
        s.parts,
        [
            Part::file(0.0, 4.0),
            Part::file(30.0, 35.0).fade(Some(0.5), None),
            Part::silence(1.0).fade(None, Some(0.002)),
            reversed(10.0, 12.0).times(2).fade(Some(0.4), Some(0.4 - 0.1)),
            Part::file(50.0, 60.0),
        ]
    );
    assert_eq!((s.start, s.end), (5.0, Some(13.0)), "mirrored in 4 to 14");
    assert_eq!(s.vamps[0], Vamp { start: 7.0, end: 8.5 });
    s.reverse_parts(1..4, FILE);
    assert_eq!(s.parts.len(), before.parts.len());
    for (now, then) in s.parts.iter().zip(&before.parts) {
        assert_eq!((now.material, now.fade), (then.material, then.fade));
        assert!(close(now.fade_before.unwrap_or(-1.0), then.fade_before.unwrap_or(-1.0)));
    }
    assert_eq!((s.start, s.end), (before.start, before.end));
    assert_times(&s.jump_marks(), &before.jump_marks());
    for (now, then) in s.vamps.iter().zip(&before.vamps) {
        assert!(close(now.start, then.start) && close(now.end, then.end), "{now:?} {then:?}");
    }
    assert_eq!(s.reverse_parts(5..9, FILE), Remap::identity());
}

#[test]
fn set_parts_follows_material_that_was_reversed() {
    let mut s = cue(vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)]);
    (s.start, s.end) = (2.0, Some(8.0));
    s.marks = Mark::jumps([3.0, 14.0]);
    let mut edited = s.clone();
    edited.reverse_parts(0..1, FILE);
    s.set_parts(vec![reversed(0.0, 10.0), Part::file(20.0, 30.0)], FILE);
    assert_eq!(s, edited);
    // Matched piece by piece: the file's stretches come in another order than the cue's.
    let mut s = cue(vec![Part::file(0.0, 30.0)]);
    s.marks = Mark::jumps([5.0, 15.0]);
    s.vamps = vec![Vamp { start: 2.0, end: 28.0 }];
    s.set_parts(vec![reversed(10.0, 30.0), reversed(0.0, 10.0)], FILE);
    assert_times(&s.jump_marks(), &[15.0, 25.0]);
    s.set_parts(vec![reversed(0.0, 30.0)], FILE);
    assert_times(&s.jump_marks(), &[15.0, 25.0]);
}

/// A cue played backwards as a whole: its parts the last one first, and one set to play backwards itself forwards.
#[test]
fn a_reversed_cue_turns_its_parts_round() {
    let mut s = cue(vec![Part::file(0.0, 10.0), reversed(20.0, 30.0), Part::file(40.0, 44.0)]);
    (s.start, s.end) = (2.0, Some(23.0));
    s.marks = Mark::jumps([3.0, 12.0]);
    s.vamps = vec![Vamp { start: 4.0, end: 6.0 }];
    let before = s.clone();
    let heard_before: Vec<Option<f64>> = (1..24).map(|i| s.file_time(f64::from(i) - 0.5, FILE)).collect();
    s.set_reversed(true, FILE);
    assert_eq!(
        s.parts,
        [Part::file(40.0, 44.0), reversed(20.0, 30.0), Part::file(0.0, 10.0)],
        "set as before"
    );
    let heard = [reversed(40.0, 44.0), Part::file(20.0, 30.0), reversed(0.0, 10.0)];
    assert_eq!(s.heard_parts(FILE), heard);
    assert_eq!((s.start, s.end), (1.0, Some(22.0)));
    assert_times(&s.jump_marks(), &[12.0, 21.0]);
    assert_eq!(s.vamps, [Vamp { start: 18.0, end: 20.0 }]);
    for (i, was) in heard_before.iter().enumerate() {
        assert!(close(s.file_time(23.5 - i as f64, FILE).unwrap(), was.unwrap()), "{i}");
    }
    // Edits go by what is heard.
    let mut split = s.clone();
    split.split_part_at(1.0, FILE);
    assert_eq!(split.heard_parts(FILE)[..2], [reversed(43.0, 44.0), reversed(40.0, 43.0)]);
    assert_eq!(split.join_into(1, FILE).unwrap().0, Join::Same);
    split.trim_part(0, 43.0, 43.5, FILE);
    assert_times(&split.jump_marks(), &[11.5, 20.5]);
    s.reverse_parts(0..1, FILE);
    assert_eq!(s.heard_parts(FILE)[0], Part::file(40.0, 44.0), "forwards in a reversed cue");
    s.reverse_parts(0..1, FILE);
    s.set_reversed(false, FILE);
    assert_eq!(s, before);
}

#[test]
fn a_reversed_cue_without_parts_plays_its_file_from_the_end() {
    let mut s = SoundCue { start: 5.0, end: Some(30.0), ..SoundCue::new("a.wav") };
    s.marks = Mark::jumps([10.0]);
    s.vamps = vec![Vamp { start: 12.0, end: 20.0 }];
    let before = s.clone();
    s.set_reversed(true, FILE);
    assert!(!s.has_parts());
    assert_eq!((s.start, s.end), (70.0, Some(95.0)));
    assert_eq!(s.vamps, [Vamp { start: 80.0, end: 88.0 }]);
    assert_times(&s.jump_marks(), &[90.0]);
    assert_eq!((s.file_time(0.0, FILE), s.file_time(90.0, FILE)), (Some(100.0), Some(10.0)));
    assert_eq!(s.cue_times(10.0, FILE), [90.0]);
    let passes = s.resolve(FILE);
    assert_eq!((passes.len(), passes[0].from, passes[0].reversed), (1, Some(0.0), true));
    // The first cut takes what is heard, and is taken back.
    let mut cut = s.clone();
    cut.first_cut(FILE);
    assert_eq!((&cut.parts[..], cut.start, cut.end), (&[Part::file(5.0, 30.0)][..], 0.0, None));
    assert_times(&cut.jump_marks(), &[20.0]);
    cut.set_parts(Vec::new(), FILE);
    assert_eq!(cut, s);
    s.set_reversed(false, FILE);
    assert_eq!(s, before);
    // The file's length is not known: only that it is to play backwards.
    s.set_reversed(true, f64::INFINITY);
    assert_eq!((s.start, s.end, s.reversed), (5.0, Some(30.0), true));
    assert!(s.heard_parts(f64::INFINITY).is_empty());
}
