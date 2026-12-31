//! Triggers of sound cues: that what they start begins on their frame, belongs to their cue and is there in time.

use super::*;

pub(super) mod own;
mod tracks;

/// The music is heard on the left, what it starts on the right.
fn left(number: &str, file: &str, marks: Vec<Mark>) -> Cue {
    with_sound(sound(number, file), |s| {
        s.pan = -1.0;
        s.marks = marks;
    })
}

fn right(number: &str, file: &str) -> Cue {
    with_sound(sound(number, file), |s| s.pan = 1.0)
}

pub(super) fn starts_on(at: f64, cue: CueId, passes: Passes) -> Mark {
    let trigger = MarkTrigger { id: TriggerId::new(), starts: Some(CueStart::Link(cue)), passes };
    Mark { at, does: MarkFunction::Trigger(trigger) }
}

pub(super) fn starts(at: f64, cue: &Cue) -> Mark {
    starts_on(at, cue.id, Passes::Every)
}

/// Renders `frames` in callbacks of `length`, with a tick after each; the frames at which the right side begins to sound.
fn begins(rig: &mut Rig, frames: usize, length: usize) -> Vec<usize> {
    let mut out = vec![0.0; length * 2];
    let (mut found, mut sounds) = (Vec::new(), false);
    for callback in 0..frames.div_ceil(length) {
        rig.mixer.process(&mut out);
        for (i, frame) in out.chunks(2).enumerate() {
            let heard = frame[1] != 0.0;
            if heard && !sounds {
                found.push(callback * length + i);
            }
            sounds = heard;
        }
        rig.ms += length as u64;
        let now = rig.now();
        rig.runner.tick(now);
    }
    found
}

fn armed(cues: Vec<Cue>) -> Rig {
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let mut rig = Rig::new(cues);
    ids.into_iter().for_each(|id| rig.wait_armed(id));
    rig
}

const LENGTHS: [usize; 5] = [1, 5, 10, 32, 100];

#[test]
fn what_a_trigger_starts_begins_on_its_frame() {
    for length in LENGTHS {
        let (hit, late) = (right("2", "len50.wav"), right("3", "len50.wav"));
        let marks = vec![starts(0.7, &late), starts(0.345, &hit)];
        let mut rig = armed(vec![left("1", "len1000.wav", marks), hit, late]);
        rig.act(Action::Go);
        assert_eq!(begins(&mut rig, 1100, length), [345, 700], "callbacks of {length}");
        assert_eq!(not_armed_warnings(&mut rig), []);
        assert!(rig.runner.is_idle(), "{:?}", rig.active());
    }
}

#[test]
fn it_does_so_at_the_rate_of_a_sound_card() {
    for length in [64, 256, 441, 1024, 2048] {
        let hit = right("2", "len4800.wav");
        let music = left("1", "len96000.wav", vec![starts(0.5, &hit), starts(1.2345, &hit)]);
        let show = Show { cues: vec![music.clone(), hit.clone()], ..Show::default() };
        let mut rig = Rig::with(show, EngineConfig::new(48_000, 2));
        rig.wait_armed(music.id);
        rig.wait_armed(hit.id);
        // (Nothing has played yet, but frames were given out.)
        let mut before = 0;
        rig.act(Action::Go);
        let (mut found, mut sounds) = (Vec::new(), false);
        let mut out = vec![0.0; length * 2];
        let (t0, mut first) = (rig.now(), None);
        while before < 90_000 {
            rig.mixer.process(&mut out);
            for (i, frame) in out.chunks(2).enumerate() {
                first = first.or((frame[0] != 0.0).then_some(before + i));
                if frame[1] != 0.0 && !sounds {
                    found.push(before + i);
                }
                sounds = frame[1] != 0.0;
            }
            before += length;
            rig.runner.tick(t0 + Duration::from_secs_f64(before as f64 / 48_000.0));
        }
        assert_eq!((first, found), (Some(0), vec![24_000, 59_256]), "{length}");
    }
}

#[test]
fn in_a_loop_it_goes_by_the_pass() {
    for length in LENGTHS {
        let (every, second) = (right("2", "len20.wav"), right("3", "len20.wav"));
        let marks = vec![starts(0.1, &every), starts_on(0.25, second.id, Passes::only([2, 4]))];
        let music = with_sound(left("1", "len400.wav", marks), |s| s.loop_mode = Repeat::Times(3));
        let mut rig = armed(vec![music, every, second]);
        rig.act(Action::Go);
        assert_eq!(begins(&mut rig, 1300, length), [100, 500, 650, 900], "callbacks of {length}");
    }
    // Where nothing repeats the passes do not count.
    let hit = right("2", "len20.wav");
    let marks = vec![starts_on(0.1, hit.id, Passes::only([3]))];
    let mut rig = armed(vec![left("1", "len400.wav", marks), hit]);
    rig.act(Action::Go);
    assert_eq!(begins(&mut rig, 500, 10), [100]);
}

/// The place in the file as it is heard: with parts in cue time.
#[test]
fn with_parts_it_goes_by_the_time_of_the_cue() {
    let hit = right("2", "len20.wav");
    let mut music = arranged("1", "len2000.wav", arrangement());
    if let CueKind::Sound(s) = &mut music.kind {
        (s.pan, s.marks) = (-1.0, vec![starts(0.6, &hit), starts(1.1, &hit)]);
    }
    let mut rig = armed(vec![music, hit]);
    rig.act(Action::Go);
    assert_eq!(begins(&mut rig, 1500, 10), [600, 1100]);
}

/// Told as soon as it plays there: what comes too soon for its frame is started at once.
#[test]
fn too_near_to_the_start_or_a_jump_it_starts_at_once() {
    let hit = right("2", "len50.wav");
    let marks = [0.0, 0.004, 0.6, 0.704].map(|at| starts(at, &hit));
    let hit = with_second(hit, SecondTrigger::Restart);
    let music = left("1", "len1000.wav", marks.to_vec());
    let mut rig = armed(vec![music.clone(), hit]);
    rig.act(Action::Go);
    // The one at the start comes a callback late, as does the next (which starts it again).
    assert_eq!(begins(&mut rig, 100, 10), [10]);
    let now = rig.now();
    rig.runner.control(Control::Position { cue: music.id, to: PositionTo::Absolute { secs: 0.6 } }, now);
    assert_eq!(begins(&mut rig, 90, 10), [10]);
    assert_eq!(begins(&mut rig, 60, 10), [14]);
}

#[test]
fn a_deleted_or_disarmed_cue_is_not_started_and_an_edit_counts_at_once() {
    let (gone, off) = (right("2", "len50.wav"), disarmed(right("3", "len50.wav")));
    let (one, other) = (right("4", "len50.wav"), right("5", "len50.wav"));
    let marks = vec![
        starts(0.1, &gone),
        starts(0.2, &off),
        starts(0.3, &one),
        starts(0.4, &one),
        Mark { at: 0.45, does: MarkFunction::Trigger(MarkTrigger::default()) },
    ];
    let ids = [one.id, other.id];
    let mut rig = armed(vec![left("1", "len1000.wav", marks), off, one, other]);
    rig.act(Action::Go);
    rig.run(100);
    edit_sound(&mut rig, "1", |s| {
        for mark in &mut s.marks {
            // Another cue; its time as well, but that only counts from the next start on.
            if let MarkFunction::Trigger(trigger) = &mut mark.does
                && mark.at == 0.3
            {
                trigger.starts = Some(CueStart::Link(ids[1]));
                mark.at = 0.35;
            }
        }
        s.marks.retain(|mark| mark.at != 0.4);
    });
    rig.run(190);
    assert_eq!(rig.active(), ["1", "5"]);
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
    assert_eq!(rig.runner.take_notices(), []);
}

#[test]
fn a_running_cue_takes_its_second_trigger_when_it_is_due() {
    let run = |second: SecondTrigger, wait: u64| {
        let hit = with_second(right("2", "len900.wav"), second);
        let marks = vec![starts(0.1, &hit), starts(0.5, &hit)];
        let mut rig = armed(vec![left("1", "len1000.wav", marks), hit]);
        rig.act(Action::Go);
        rig.run(wait);
        rig
    };
    let mut rig = run(SecondTrigger::Stop, 490);
    // (Told by now.)
    assert!(active_state(&rig, "2").unwrap().fading_out.is_none());
    assert_eq!(rig.active(), ["1", "2"]);
    rig.run(30);
    assert_eq!(rig.active(), ["1"]);
    let mut rig = run(SecondTrigger::Pause, 490);
    assert_eq!(paused(&rig), [false, false]);
    rig.run(10);
    assert_eq!(paused(&rig), [false, true]);
    let rig = run(SecondTrigger::Ignore, 600);
    assert!((elapsed(&rig, "2") - 0.5).abs() < 0.011);
    // Started again there: the old one plays on until the new one begins.
    let mut rig = run(SecondTrigger::Restart, 460);
    let heard = rig.render(100);
    assert!(heard.chunks(2).all(|frame| frame[1] != 0.0));
    assert!((elapsed(&rig, "2") - 0.06).abs() < 0.011, "{}", elapsed(&rig, "2"));
}

#[test]
fn cues_without_sound_are_carried_out_when_they_are_due() {
    let music = CueId::new();
    let mut fade = fade("2", Targets::Cues(vec![music]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut fade.kind {
        f.volume_db = Some(-20.0);
    }
    let mut late = stop_cue("3", Targets::Cues(vec![music]));
    late.pre_wait = 0.1;
    let mut cue = left("1", "len1000.wav", vec![starts(0.3, &fade), starts(0.5, &late)]);
    cue.id = music;
    let mut rig = armed(vec![cue, fade, late]);
    rig.act(Action::Go);
    rig.run(290);
    assert!(level_of(&rig, "1") > -0.1);
    rig.run(10);
    assert_eq!(elapsed_of_fade(&rig, "2"), Some(0.0));
    rig.run(50);
    assert!((-15.0..-5.0).contains(&level_of(&rig, "1")), "{}", level_of(&rig, "1"));
    rig.run(240);
    assert_eq!(rig.active(), ["1"]);
    rig.run(30);
    assert!(rig.active().is_empty());
}

fn elapsed_of_fade(rig: &Rig, number: &str) -> Option<f64> {
    let id = id_of(rig, number);
    rig.runner.state(rig.now()).fading.iter().find(|fade| fade.cue == id).map(|fade| fade.elapsed)
}

/// It is of the same GO, so what is exclusive leaves the music alone, and the music's end does not wait for it.
#[test]
fn what_it_starts_belongs_to_its_cue_and_does_not_prolong_it() {
    let hit = with_others(right("2", "len900.wav"), effect(OthersAction::FadeOut, 0.0));
    let next = sound("3", "len300.wav");
    let music = with_follow(left("1", "len500.wav", vec![starts(0.3, &hit)]), FollowWhen::End);
    let group = with_follow(group_of("G", GroupMode::All, vec![music]), FollowWhen::End);
    let mut rig = armed(vec![group, next, hit]);
    rig.act(Action::Go);
    rig.run(400);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
    assert!(active_state(&rig, "1").unwrap().fading_out.is_none());
    rig.run(150);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
}

#[test]
fn a_preview_and_a_cue_on_its_way_out_start_nothing() {
    let hit = right("2", "len300.wav");
    let mut rig = armed(vec![left("1", "len1000.wav", vec![starts(0.4, &hit)]), hit]);
    preview_on_main_pair(&mut rig);
    let music = cue_id(&rig, "1");
    rig.act(Action::Preview(music));
    wait_preview_playing(&mut rig);
    rig.run(600);
    assert!(rig.active().is_empty());
    rig.act(Action::StopPreview);
    rig.act(Action::Go);
    rig.run(300);
    rig.runner.control(Control::FadeCue { cue: music, time: 0.5 }, rig.t0 + Duration::from_millis(rig.ms));
    rig.run(300);
    assert_eq!(rig.active(), ["1"]);
}

/// What was told is stopped with everything else before it is heard; and what waits can be paused.
#[test]
fn what_waits_for_its_frame_can_be_stopped_and_paused() {
    let setup = || {
        let hit = right("2", "len300.wav");
        let mut rig = armed(vec![left("1", "len1000.wav", vec![starts(0.4, &hit)]), hit]);
        rig.act(Action::Go);
        rig.run(390);
        assert_eq!(rig.active(), ["1", "2"]);
        assert_eq!((elapsed(&rig, "2"), active_state(&rig, "2").unwrap().loading), (0.0, false));
        rig
    };
    let mut rig = setup();
    rig.act(Action::StopAll);
    assert!(rig.render(200).chunks(2).all(|frame| frame[1] == 0.0));
    assert!(rig.runner.is_idle());
    let mut rig = setup();
    rig.act(Action::PauseAll);
    rig.run(500);
    assert_eq!((elapsed(&rig, "1") * 100.0).round(), 38.0);
    rig.act(Action::ResumeAll);
    rig.run(200);
    assert!((elapsed(&rig, "1") - 0.58).abs() < 0.021 && (elapsed(&rig, "2") - 0.2).abs() < 0.021);
    // A fade begins with it.
    let mut rig = setup();
    let hit = cue_id(&rig, "2");
    let now = rig.now();
    rig.runner.control(Control::Volume { cue: hit, db: -20.0, fade: 0.2, relative: false }, now);
    rig.run(120);
    assert!(level_of(&rig, "2") > -15.0, "{}", level_of(&rig, "2"));
    rig.run(150);
    assert!((level_of(&rig, "2") + 20.0).abs() < 0.1);
}

#[test]
fn what_it_starts_is_loaded_with_its_cue() {
    let other = right("3", "len70.wav");
    let hit = left("2", "len60.wav", vec![starts(0.01, &other)]);
    let start = start_cue("4", Targets::Cues(vec![CueId::new()]), None);
    let music = left("1", "len1000.wav", vec![starts(0.5, &hit), starts(0.6, &start)]);
    let filler = (0..5).map(|i| sound("x", &format!("len{}.wav", 100 + i)));
    let cues = std::iter::once(music).chain(filler).chain([hit, other, start]).collect();
    let mut rig = Rig::new(cues);
    let ids = [id_of(&rig, "2"), id_of(&rig, "3")];
    ids.into_iter().for_each(|id| rig.wait_armed(id));
    // Also while the music plays and the playhead is elsewhere.
    rig.act(Action::Go);
    let last = id_of(&rig, "4");
    rig.act(Action::SetPlayhead(last));
    rig.run(20);
    assert!(ids.into_iter().all(|id| rig.runner.is_armed(id)));
    rig.act(Action::StopAll);
    rig.run(20);
    rig.act(Action::SetPlayhead(last));
    assert!(!rig.runner.is_armed(ids[1]));
}

/// One whose file is missing or still being read breaks nothing.
#[test]
fn a_cue_that_cannot_be_played_is_told_of() {
    let hit = right("2", "missing.wav");
    let mut rig = Rig::new(vec![left("1", "len500.wav", vec![starts(0.1, &hit)]), hit]);
    let music = cue_id(&rig, "1");
    rig.wait_armed(music);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["1"]);
    let told = rig.runner.take_notices();
    assert!(matches!(told[..], [Notice::CueFailed { .. }]), "{told:?}");
}

#[test]
fn a_circle_without_time_is_broken_off() {
    let mut one = with_second(left("1", "len1000.wav", vec![]), SecondTrigger::Restart);
    let two = with_second(right("2", "len1000.wav"), SecondTrigger::Restart);
    let two = with_sound(two, |s| s.marks = vec![starts(0.0, &one)]);
    if let CueKind::Sound(s) = &mut one.kind {
        s.marks = vec![starts(0.0, &two)];
    }
    let mut rig = armed(vec![one, two]);
    rig.act(Action::Go);
    rig.run(1000);
    let told = rig.runner.take_notices();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(matches!(told[0], Notice::StartLoop { .. }));
    rig.run(1000);
    assert!(rig.runner.is_idle());
    // With time between them it is what somebody wants to hear.
    let mut one = with_second(left("1", "len200.wav", vec![]), SecondTrigger::Restart);
    let two = with_sound(right("2", "len200.wav"), |s| s.marks = vec![starts(0.15, &one)]);
    if let CueKind::Sound(s) = &mut one.kind {
        s.marks = vec![starts(0.15, &two)];
    }
    let mut rig = armed(vec![one, two]);
    rig.act(Action::Go);
    rig.run(10_000);
    assert!(!rig.runner.is_idle());
    assert_eq!(rig.runner.take_notices(), []);
}

/// A stop, a pause or a fade that comes first leaves alone what comes after it at the same moment, as without triggers:
/// in one group, or by two triggers at one place.
#[test]
fn what_acts_on_all_comes_before_what_starts_after_it() {
    let all = || Targets::All(AllKeyword::All);
    let first = [
        stop_cue("2", all()),
        pause_cue("2", all(), PauseAction::Pause),
        fade("2", all(), VolumeAction::FadeOut, Some(0.05)),
    ];
    for first in first {
        for grouped in [false, true] {
            let (hit, sent) = (right("3", "len500.wav"), midi("4"));
            let mut cues = vec![first.clone(), hit, sent];
            let marks = if grouped {
                cues = vec![group_of("5", GroupMode::All, cues)];
                vec![starts(0.4, &cues[0])]
            } else {
                cues.iter().map(|cue| starts(0.4, cue)).collect()
            };
            cues.insert(0, left("1", "len1000.wav", marks));
            let mut rig = armed(cues);
            let recorder = devices::MidiRecorder::default();
            rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
            rig.act(Action::Go);
            rig.run(390);
            assert_eq!((rig.active(), recorder.count()), (vec!["1".to_owned()], 0));
            rig.run(110);
            let hit = active_state(&rig, "3").unwrap();
            assert!(!hit.paused && hit.fading_out.is_none() && hit.level_db > -0.1, "{first:?} {grouped}");
            assert!((hit.elapsed - 0.1).abs() < 0.021, "{first:?} {grouped}: {}", hit.elapsed);
            assert_eq!(recorder.count(), 1, "{first:?} {grouped}");
        }
    }
    // Also where the first ends the music, as played, so in a load, and at the music's very start.
    for (at, load) in [(0.4, false), (0.4, true), (0.0, false), (0.0, true)] {
        let mut music = left("1", "len1000.wav", vec![]);
        let stop = stop_cue("2", Targets::Cues(vec![music.id]));
        let (hit, sent) = (right("3", "len500.wav"), midi("4"));
        if let CueKind::Sound(sound) = &mut music.kind {
            sound.marks = [&stop, &hit, &sent].map(|cue| starts(at, cue)).to_vec();
        }
        let mut rig = armed(vec![music, stop, hit, sent]);
        know_lengths(&mut rig, &["len1000.wav", "len500.wav"]);
        let recorder = devices::MidiRecorder::default();
        rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
        let first = cue_id(&rig, "1");
        if load {
            rig.ms = 450;
            rig.act(Action::StartAt(first, 450));
        } else {
            rig.act(Action::Go);
            rig.run(450);
        }
        assert_eq!(
            (rig.active(), recorder.count()),
            (vec!["3".to_owned()], usize::from(!load)),
            "{at} {load}"
        );
    }
}

/// What sends or acts on something else does not delay a sound that starts with it: neither beside it in a group nor as
/// the next of its chain.
#[test]
fn a_sound_after_a_cue_without_sound_begins_on_the_frame_as_well() {
    let old = sound("4", "len70.wav");
    let stop = || with_follow(stop_cue("5", Targets::Cues(vec![old.id])), FollowWhen::Start);
    let sent = || with_follow(midi("6"), FollowWhen::Start);
    for mode in [GroupMode::All, GroupMode::Sequence] {
        let all = group_of("2", mode, vec![stop(), sent(), right("3", "len50.wav")]);
        let mut rig = armed(vec![left("1", "len1000.wav", vec![starts(0.345, &all)]), all, old.clone()]);
        let recorder = devices::MidiRecorder::default();
        rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
        rig.act(Action::Go);
        assert_eq!(begins(&mut rig, 340, 10), [0; 0]);
        assert_eq!(recorder.count(), 0);
        assert_eq!(begins(&mut rig, 260, 10), [5]);
        assert_eq!((recorder.count(), rig.runner.take_notices()), (1, vec![]));
    }
}

/// A music that starts itself again at a trigger does so on the frame, and what else is started there or just before
/// comes all the same.
#[test]
fn a_cue_that_starts_itself_again_starts_the_others_too() {
    for others in [vec![], vec![0.38], vec![0.4], vec![0.4, 0.4]] {
        for first in [false, true] {
            let mut music = with_second(right("1", "len1000.wav"), SecondTrigger::Restart);
            let sent = midi("2");
            let again = starts(0.4, &music);
            if let CueKind::Sound(sound) = &mut music.kind {
                sound.marks = others.iter().map(|at| starts(*at, &sent)).collect();
                sound.marks.insert(if first { 0 } else { others.len() }, again);
            }
            let mut rig = armed(vec![music, sent]);
            let recorder = devices::MidiRecorder::default();
            rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
            rig.act(Action::Go);
            rig.run(1300);
            assert_eq!((rig.active(), recorder.count()), (vec!["1".to_owned()], 3 * others.len()));
            let into = elapsed(&rig, "1");
            let late = if others.is_empty() { 0.011 } else { 0.07 };
            assert!((into - 0.1).abs() < late, "{others:?} {first}: {into}");
        }
    }
}

/// Whether a cue still runs counts at the moment of the trigger, not when the engine tells of it.
#[test]
fn a_cue_over_just_before_the_trigger_is_started_again() {
    for last in [80, 90, 95, 99] {
        let hit = right("3", &format!("len{last}.wav"));
        let first = with_follow(wait("2", 0.0), FollowWhen::Start);
        let marks = vec![starts(0.3, &first), starts(0.4, &first)];
        let mut rig = armed(vec![left("1", "len1000.wav", marks), first, hit]);
        rig.act(Action::Go);
        rig.run(430);
        assert_eq!(rig.active(), ["1", "3"], "{last}");
        assert!(elapsed(&rig, "3") < 0.031);
        assert_eq!(rig.runner.take_notices(), []);
    }
}

/// Stopped, the music starts nothing more, also what it has told of already; paused, it does so once it goes on.
#[test]
fn nothing_is_started_after_a_stop() {
    for stop in [Action::StopAll, Action::FadeAll, Action::PauseAll] {
        for ms in 380..=400 {
            let sent = midi("2");
            let mut rig = armed(vec![left("1", "len1000.wav", vec![starts(0.4, &sent)]), sent]);
            let recorder = devices::MidiRecorder::default();
            rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
            rig.act(Action::Go);
            for _ in 0..ms - 5 {
                rig.mixer.process(&mut [0.0; 2]);
                rig.ms += 1;
                let now = rig.now();
                rig.runner.tick(now);
            }
            // What the engine tells of just now is read only after that.
            rig.mixer.process(&mut [0.0; 10]);
            rig.ms += 5;
            rig.act(stop);
            let before = recorder.count();
            rig.run(100);
            assert_eq!(recorder.count(), before, "{stop:?} at {ms}");
            if stop == Action::PauseAll {
                rig.act(Action::ResumeAll);
                rig.run(200);
                assert_eq!(recorder.count(), 1, "at {ms}");
            }
        }
    }
}

/// Two triggers at one place that jump there would come again and again, more of them each time.
#[test]
fn a_load_of_triggers_that_jump_to_themselves_is_refused() {
    let mut music = left("1", "len1000.wav", vec![]);
    let targets = Targets::Cues(vec![music.id]);
    let to = PositionTo::Absolute { secs: 0.2 };
    let again = control("2", CueKind::Position(PositionCue { targets, to, crossfade_ms: 5.0 }));
    if let CueKind::Sound(sound) = &mut music.kind {
        sound.marks = vec![starts(0.2, &again), starts(0.2, &again)];
    }
    let mut rig = armed(vec![music, again]);
    know_lengths(&mut rig, &["len1000.wav"]);
    let first = cue_id(&rig, "1");
    rig.act(Action::LoadAt(first, 500));
    let told = rig.runner.take_notices();
    assert!(matches!(told[..], [Notice::LoadRefused { .. }]), "{told:?}");
}

/// A cue that sends a MIDI message.
pub(super) fn midi(number: &str) -> Cue {
    control(number, CueKind::Midi(MidiCue { messages: vec![MidiMessage::NoteOff { channel: 0, note: 1 }] }))
}

/// Loaded at a time, what triggers have started by then is where it would be, nothing is sent, and only what comes later
/// is started once it plays.
#[test]
fn a_load_at_a_time_starts_what_was_passed_and_goes_on_with_the_rest() {
    for start in [false, true] {
        for ms in [450, 390, 400, 410] {
            let (early, late, sent) = (right("2", "len600.wav"), right("3", "len300.wav"), midi("4"));
            let marks = vec![starts(0.2, &early), starts(0.3, &sent), starts(0.4, &late), starts(0.8, &sent)];
            let mut rig = armed(vec![left("1", "len1000.wav", marks), early, late, sent]);
            know_lengths(&mut rig, &["len1000.wav", "len600.wav", "len300.wav"]);
            let recorder = devices::MidiRecorder::default();
            rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
            let first = cue_id(&rig, "1");
            rig.act(if start { Action::StartAt(first, ms) } else { Action::LoadAt(first, ms) });
            if !start {
                let gone = if ms < 400 { vec!["1", "2"] } else { vec!["1", "2", "3"] };
                assert_eq!(sorted(rig.active()), gone, "loaded at {ms}");
                rig.run(100);
                assert_eq!(paused(&rig), vec![true; gone.len()]);
                rig.act(Action::Go);
            }
            // At 700 the last one is over.
            assert_eq!(rig.runner.state(rig.now()).tails.len(), 0);
            rig.run(720 - ms / 10 * 10 - 100);
            assert_eq!(sorted(rig.active()), ["1", "2", "3"], "at {ms}");
            assert!((elapsed(&rig, "3") - 0.22).abs() < 0.03, "at {ms}: {}", elapsed(&rig, "3"));
            rig.run(150);
            assert_eq!((sorted(rig.active()), recorder.count()), (vec!["1".to_owned(), "2".into()], 0));
            rig.run(100);
            assert_eq!((rig.active(), recorder.count()), (vec!["1".to_owned()], 1), "at {ms}");
            rig.run(200);
            assert!(rig.runner.is_idle());
            assert_eq!(rig.runner.take_notices(), []);
        }
    }
}
