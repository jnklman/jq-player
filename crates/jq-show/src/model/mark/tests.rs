use serde_json::json;

use super::*;
use crate::model::{
    ControlKind, Cue, GroupCue, GroupMode, Repeat, SceneCue, SoundCue, Targets, Vamp, show_file_json,
};
use crate::{Editor, Part};

/// A trigger that starts `cue`.
fn link(at: f64, cue: CueId) -> Mark {
    Mark::trigger(at, Some(CueStart::Link(cue)))
}

fn id_of(mark: &Mark) -> TriggerId {
    mark.as_trigger().unwrap().id
}

fn sound(marks: Vec<Mark>) -> Cue {
    Cue::new(CueKind::Sound(SoundCue { marks, ..SoundCue::new("a.wav") }))
}

fn marks_of(cue: &Cue) -> &[Mark] {
    let CueKind::Sound(sound) = &cue.kind else { panic!("a sound cue") };
    &sound.marks
}

fn links(cue: &Cue) -> Vec<Option<CueId>> {
    let of = |trigger: &MarkTrigger| match trigger.starts {
        Some(CueStart::Link(id)) => Some(id),
        _ => None,
    };
    cue.triggers().map(|(_, trigger)| of(trigger)).collect()
}

#[test]
fn a_jump_mark_is_a_number_and_a_trigger_an_object() {
    let (id, cue) = (TriggerId::new(), CueId::new());
    let trigger = MarkTrigger { id, starts: Some(CueStart::Link(cue)), passes: Passes::only([5, 2]) };
    let marks = vec![Mark::jump(1.5), Mark { at: 2.0, does: MarkFunction::Trigger(trigger) }];
    let written = json!([
        1.5,
        { "at": 2.0, "trigger": { "id": id, "starts": { "link": cue }, "passes": [2, 5] } },
    ]);
    assert_eq!(serde_json::to_value(&marks).unwrap(), written);
    assert_eq!(serde_json::from_value::<Vec<Mark>>(written).unwrap(), marks);
    // As every file has had them, whole numbers too.
    let plain: SoundCue = serde_json::from_value(json!({ "file": "a.wav", "marks": [4, 8.25] })).unwrap();
    assert_eq!(plain.marks, Mark::jumps([4.0, 8.25]));

    // Of one that has nothing set the file holds only the id; without that it gets one.
    let mut show = Show { cues: vec![sound(vec![Mark::trigger(3.0, None)])], ..Show::default() };
    let file: serde_json::Value = serde_json::from_slice(&show_file_json(&show)).unwrap();
    let id = id_of(&marks_of(&show.cues[0])[0]);
    assert_eq!(file["cues"][0]["marks"], json!([{ "at": 3.0, "trigger": { "id": id } }]));
    let bare: Mark = serde_json::from_value(json!({ "at": 3.0, "trigger": {} })).unwrap();
    assert!(bare.does_same(&marks_of(&show.cues[0])[0]));
    let error = serde_json::from_value::<Mark>(json!("4")).unwrap_err().to_string();
    assert!(error.contains("a mark"), "{error}");

    // Copied by hand, two of a cue have the same id; two cues may.
    let twice = marks_of(&show.cues[0])[0].clone();
    show.cues[0] = sound(vec![twice.clone(), Mark { at: 5.0, ..twice.clone() }]);
    show.cues.push(sound(vec![twice.clone()]));
    show.cues.iter_mut().for_each(Cue::mend_marks);
    let marks = marks_of(&show.cues[0]);
    assert_eq!(id_of(&marks[0]), id_of(&twice));
    assert_ne!(id_of(&marks[1]), id_of(&twice));
    assert_eq!(marks_of(&show.cues[1]), [twice]);
}

#[test]
fn passes_are_read_and_written_as_a_list() {
    let text = |passes: &[u32]| Passes::only(passes.iter().copied()).to_string();
    assert_eq!(text(&[]), "");
    assert_eq!(text(&[5, 2, 2]), "2, 5");
    assert_eq!(text(&[10, 2, 5, 8, 9]), "2, 5, 8-10");
    assert_eq!(text(&[1, 2, 4, u32::MAX]), "1, 2, 4, 4294967295");
    for (typed, passes) in [
        ("", Passes::Every),
        ("  ", Passes::Every),
        ("2, 5", Passes::Only(vec![2, 5])),
        ("8 – 10,2 ,5, 9", Passes::Only(vec![2, 5, 8, 9, 10])),
        ("3-3", Passes::Only(vec![3])),
    ] {
        assert_eq!(Passes::parse(typed).as_ref(), Some(&passes), "{typed}");
        assert_eq!(Passes::parse(&passes.to_string()), Some(passes));
    }
    for wrong in ["0", "a", "2,", "5-2", "-3", "+3", "2-4-6", "1.5", "2 5", "1-4000000000", "10000"] {
        assert_eq!(Passes::parse(wrong), None, "{wrong}");
    }

    let read = |passes| serde_json::from_value::<Passes>(passes).unwrap();
    assert_eq!(read(json!([5, 0, 2, 5])), Passes::Only(vec![2, 5]));
    assert_eq!([read(json!(null)), read(json!([])), read(json!([0]))], [const { Passes::Every }; 3]);
    let some = Passes::only([2, 5]);
    assert!(some.includes(5) && !some.includes(3) && Passes::Every.includes(3));
}

#[test]
fn jump_marks_are_counted_and_set_without_the_triggers() {
    let triggers = [link(1.0, CueId::new()), Mark::trigger(4.0, None)];
    let mut sound = SoundCue {
        marks: vec![triggers[0].clone(), Mark::jump(2.0), triggers[1].clone(), Mark::jump(6.0)],
        ..SoundCue::new("a.wav")
    };
    assert_eq!(sound.jump_marks(), [2.0, 6.0]);
    assert_eq!(sound.triggers().map(|(at, _)| at).collect::<Vec<_>>(), [1.0, 4.0]);
    sound.set_jump_marks([5.0, 4.0]);
    let [first, second] = triggers;
    assert_eq!(sound.marks, [first.clone(), Mark::jump(4.0), second.clone(), Mark::jump(5.0)]);
    sound.set_jump_marks([]);
    assert_eq!(sound.marks, [first, second]);
}

#[test]
fn a_place_repeats_with_the_loop_or_vamp_around_it() {
    let file = 20.0;
    let mut sound = SoundCue { start: 2.0, end: Some(10.0), ..SoundCue::new("a.wav") };
    let at = |sound: &SoundCue, places: &[f64]| -> Vec<Repeat> {
        places.iter().map(|&at| sound.repeat_at(at, file)).collect()
    };
    assert_eq!(sound.repeat_at(5.0, file), Repeat::Off);
    let four = Repeat::Times(4);
    sound.loop_mode = four;
    // Its start is in it, its end is not.
    assert_eq!(at(&sound, &[1.9, 2.0, 9.9, 10.0]), [Repeat::Off, four, four, Repeat::Off]);
    // Where passes overlap, it is one of the pass that ends: as many as anywhere.
    sound.loop_gap = -2.0;
    assert_eq!(at(&sound, &[2.5, 9.0]), [four, four]);
    sound.loop_mode = Repeat::Forever;
    assert_eq!(sound.repeat_at(5.0, file), Repeat::Forever);
    // To the end of a file whose length is not known.
    sound.end = None;
    assert_eq!(sound.repeat_at(500.0, f64::INFINITY), Repeat::Forever);

    // With vamps the loop does not count, and only those that play do.
    sound = SoundCue { start: 2.0, end: Some(10.0), loop_mode: four, ..sound };
    sound.vamps = vec![
        Vamp { start: 8.0, end: 12.0 },
        Vamp { start: 3.0, end: 5.0 },
        Vamp { start: 4.0, end: 7.0 },
        Vamp { start: 1.0, end: 2.5 },
    ];
    let (vamp, off) = (Repeat::Forever, Repeat::Off);
    assert_eq!(at(&sound, &[3.0, 4.9, 5.0, 6.0, 8.0, 9.9, 10.0]), [vamp, vamp, off, off, vamp, vamp, off]);
    assert_eq!(at(&sound, &[0.5, 1.0, 2.5]), [off, vamp, off], "jumps back to before the start");
}

/// Copies of the material bring copies of its triggers, each with an id of its own.
#[test]
fn triggers_go_along_with_their_material() {
    let file = 60.0;
    let cue = CueId::new();
    let mut sound = SoundCue { marks: vec![link(5.0, cue), link(15.0, cue)], ..SoundCue::new("a.wav") };
    sound.parts = vec![Part::file(0.0, 10.0), Part::file(10.0, 20.0)];
    let [first, second] = [0, 1].map(|i| id_of(&sound.marks[i]));
    let found = |sound: &SoundCue| -> Vec<(f64, TriggerId)> {
        sound.triggers().map(|(at, trigger)| (at, trigger.id)).collect()
    };
    sound.move_part(1, 0, file);
    assert_eq!(found(&sound), [(5.0, second), (15.0, first)]);
    let before = sound.clone();

    sound.duplicate_part(0, file);
    let marks = found(&sound);
    assert_eq!(marks.iter().map(|(at, _)| *at).collect::<Vec<_>>(), [5.0, 15.0, 25.0]);
    assert_eq!((marks[0].1, marks[2].1), (second, first));
    assert!(marks[1].1 != second && marks[1].1 != first);
    assert!(sound.triggers().all(|(_, trigger)| trigger.starts == Some(CueStart::Link(cue))));
    // The part gone, its trigger is too.
    sound.remove_part(1, file);
    assert_eq!(sound, before);

    // Two passes put together through the file: what does the same becomes one, the original.
    sound.set_part_times(0, 2, file);
    assert_eq!(sound.triggers().count(), 3);
    sound.set_parts(vec![Part::file(10.0, 20.0)], file);
    assert_eq!(found(&sound), [(5.0, second)]);
}

#[test]
fn marks_at_the_same_place_stay_apart_and_all_split() {
    let file = 60.0;
    let (one, other) = (link(5.0, CueId::new()), link(5.0, CueId::new()));
    let marks = vec![Mark::jump(5.0), one, other, Mark::trigger(8.0, None), Mark::jump(12.0)];
    let mut sound = SoundCue { marks: marks.clone(), ..SoundCue::new("a.wav") };
    sound.split_at_marks(file);
    assert_eq!(sound.marks, marks);
    let edges: Vec<f64> = crate::parts::spans(&sound.parts, file).iter().map(|span| span.at).collect();
    assert_eq!(edges, [0.0, 5.0, 8.0, 12.0]);
}

#[test]
fn links_follow_copies_in_the_list() {
    let started = sound(Vec::new());
    let music = sound(vec![link(1.0, started.id), Mark::trigger(2.0, None)]);
    let outside = link(1.0, CueId::new());
    let group = Cue::new(CueKind::Group(GroupCue {
        mode: GroupMode::All,
        cues: vec![music.clone(), started.clone(), sound(vec![outside.clone()])],
    }));
    let inner = |group: &Cue| -> Vec<Cue> {
        let CueKind::Group(group) = &group.kind else { panic!("a group") };
        group.cues.clone()
    };
    for copy in [group.copy(), Cue::copies([&group], true).remove(0)] {
        let cues = inner(&copy);
        assert_ne!(cues[1].id, started.id);
        assert_eq!(links(&cues[0]), [Some(cues[1].id), None]);
        assert_eq!(marks_of(&cues[2]), std::slice::from_ref(&outside), "what is not copied stays");
        assert_eq!(id_of(&marks_of(&cues[0])[0]), id_of(&marks_of(&music)[0]));
    }
    // On the soundboard only the list's cue can be started.
    let cues = inner(&Cue::copies([&group], false)[0]);
    assert_eq!(links(&cues[0]), [Some(started.id), None]);

    let mut forgotten = group;
    forgotten.forget_links();
    assert!(inner(&forgotten).iter().flat_map(links).all(|started| started.is_none()));
    assert_eq!(inner(&forgotten)[0].triggers().count(), 2);
}

#[test]
fn edits_of_the_list_keep_what_triggers_start() {
    let (first, second) = (sound(Vec::new()), sound(Vec::new()));
    let ids = [first.id, second.id];
    let music = sound(vec![link(1.0, first.id), link(2.0, second.id)]);
    let id = music.id;
    let cues = vec![music, first, second];
    let mut editor = Editor::new(Show { cues, ..Show::default() });
    let found = |editor: &Editor, cue: CueId| links(editor.show().cue(cue).unwrap());

    // A linked copy starts the same cues, by the same triggers.
    let copy = editor.duplicate(id, true).unwrap();
    assert_eq!(marks_of(editor.show().cue(copy).unwrap()), marks_of(editor.show().cue(id).unwrap()));
    assert_eq!(found(&editor, copy), ids.map(Some));

    // The first of new group is started with it, as by a button; its cues can be started one by one.
    let group = editor.group(&ids).unwrap();
    assert_eq!(found(&editor, id), [Some(group), Some(ids[1])]);
    editor.ungroup(&[group]);
    assert_eq!(found(&editor, id), ids.map(Some));
    // One in the group goes on starting the cue beside it.
    editor.group(&[ids[0], copy]).unwrap();
    assert_eq!(found(&editor, copy)[0], Some(ids[0]));
    editor.undo();

    editor.delete(&[ids[0]]);
    assert_eq!(found(&editor, id), ids.map(Some), "missing, not forgotten");
    let show = editor.show();
    let started: Vec<_> =
        show.cue(id).unwrap().triggers().map(|(_, trigger)| show.started_by(trigger)).collect();
    assert!(started[0].is_none());
    assert_eq!(started[1].map(|cue| cue.id), Some(ids[1]));
}

#[test]
fn only_cues_of_the_list_are_started() {
    let scene = Cue::new(CueKind::Scene(SceneCue {}));
    let button = crate::BoardButton::own(crate::Cell::new(0, 0), sound(Vec::new()));
    let own = button.cue_id().unwrap();
    let page = crate::BoardPage { buttons: vec![button], ..crate::BoardPage::new("One".into()) };
    let scene_id = scene.id;
    let show = Show { cues: vec![scene], soundboard: vec![page], ..Show::default() };
    let starts = |cue| show.started_by(link(1.0, cue).as_trigger().unwrap()).is_some();
    assert!(show.cue(own).is_some() && !starts(own) && !starts(scene_id));
}

#[test]
fn circles_are_found() {
    let mut cues: Vec<Cue> = (0..5).map(|_| sound(Vec::new())).collect();
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let set = |cue: &mut Cue, to: CueId| {
        let CueKind::Sound(sound) = &mut cue.kind else { panic!("a sound cue") };
        sound.marks = vec![link(1.0, to)];
    };
    // 0 → 1 → 2 → 1; 3 starts itself; 4 nothing.
    set(&mut cues[0], ids[1]);
    set(&mut cues[1], ids[2]);
    set(&mut cues[2], ids[1]);
    set(&mut cues[3], ids[3]);
    let show = Show { cues: cues.clone(), ..Show::default() };
    let found = |show: &Show| -> Vec<bool> { ids.iter().map(|id| show.triggers_itself(*id)).collect() };
    assert_eq!(found(&show), [false, true, true, true, false]);

    // By a start cue, and by the group the cue is in.
    let start = Cue::new(CueKind::control(ControlKind::StartStop, Targets::Cues(vec![ids[0]])));
    set(&mut cues[0], start.id);
    let mut group = Cue::new(CueKind::Group(GroupCue::default()));
    set(&mut cues[4], group.id);
    if let CueKind::Group(inside) = &mut group.kind {
        inside.cues.push(cues.pop().unwrap());
    }
    // Only a group with it starts it, not one that starts something else.
    set(&mut cues[3], group.id);
    cues.extend([start, group]);
    let show = Show { cues, ..Show::default() };
    assert_eq!(found(&show), [true, true, true, false, true]);
}

#[test]
fn a_preset_put_in_place_keeps_what_the_triggers_start() {
    let cues = [CueId::new(), CueId::new()];
    let old = [link(1.0, cues[0]), Mark::jump(2.0), link(3.0, cues[1])];
    // The second is known by its id, the first is the next without one.
    let mut known = Mark::trigger(4.0, None);
    known.as_trigger_mut().unwrap().id = id_of(&old[2]);
    let mut new = [known, Mark::trigger(5.0, None), Mark::trigger(6.0, None)];
    let fresh = id_of(&new[2]);
    keep_triggers(&mut new, &old);
    let found: Vec<_> =
        new.iter().filter_map(Mark::as_trigger).map(|own| (own.id, own.starts.clone())).collect();
    let started = |cue: CueId| Some(CueStart::Link(cue));
    assert_eq!(
        found,
        [(id_of(&old[2]), started(cues[1])), (id_of(&old[0]), started(cues[0])), (fresh, None)]
    );
}
