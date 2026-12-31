//! Rare moments in which the one beside came to something else for good, each found by the random shows of `anything.rs`.

use super::*;
use crate::mirror::{Repaired, ToldTimer};

/// The way of the effect `kind` of cue `number`: what its wet level is now.
fn wet(rig: &Rig, number: &str) -> f64 {
    let state = active_state(rig, number).unwrap();
    let values = state.effects.iter().flat_map(|effect| &effect.values);
    values.filter(|value| value.value == EffectValue::Wet).map(|value| value.now).next().expect("moved")
}

fn delayed(number: &str) -> Cue {
    let delay = Delay { wet: 1.0, ..Delay::default() };
    with_cue(sound(number, "len9000.wav"), |cue| {
        *cue.kind.effects_mut().unwrap() = vec![Effect::new(EffectKind::Delay(delay))].into();
    })
}

/// A GO straight on a cue counts its passes anew, and that is what an oops goes back to. The first tells no playhead then, as
/// its own stays where it is.
#[test]
fn an_oops_goes_back_to_the_same_count_of_passes() {
    let first = with_repeat(sound("1", "len9000.wav"), Repeat::Times(4), SecondTrigger::Pause);
    let mut pair = Pair::new(vec![first, sound("2", "len9000.wav")]);
    let first = pair.id("1");
    let done = |rig: &Rig| rig.runner.state(rig.now()).repeat.map(|repeat| repeat.done);
    pair.act(Action::Go);
    pair.agree_after(100);
    assert_eq!(done(&pair.lead), Some(1));
    pair.act(Action::GoCue(first));
    pair.act(Action::Oops);
    pair.agree_after(100);
    assert_eq!((done(&pair.lead), done(&pair.beside)), (Some(0), Some(0)));
}

/// It stands: a glide would be held at its beginning until the resume, on the one that has it by then.
#[test]
fn an_effect_of_a_paused_cue_is_moved_at_once() {
    let mut pair = Pair::new(vec![delayed("1")]);
    let cue = pair.id("1");
    pair.act(Action::Go);
    pair.run(300);
    pair.act(Action::PauseCue(cue));
    pair.run(100);
    let effect = EffectRef::first(EffectType::Delay);
    let to = EffectTo::Value { value: EffectValue::Wet, to: 0.2, relative: false };
    pair.control(Control::CueEffect { cue, effect, to, fade: 0.0 });
    assert_eq!(wet(&pair.lead, "1"), 0.2);
    pair.agree_after(100);
    assert_eq!(wet(&pair.beside, "1"), 0.2);
    pair.act(Action::ResumeCue(cue));
    pair.agree_after(200);
}

/// The fade of a paused cue stands as well: it does not come to its end by the time that passes since a report, which would
/// make the two the same.
#[test]
fn a_fade_held_by_a_pause_is_set_right() {
    let show = Show { cues: vec![sound("1", "len9000.wav")], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(0));
    pair.reports = Some(250);
    let cue = pair.id("1");
    let fade = |rig: &mut Rig, fade: f64| {
        let now = rig.now();
        rig.runner.control(Control::Volume { cue, db: -20.0, fade, relative: false }, now);
    };
    pair.act(Action::Go);
    pair.run(300);
    pair.deaf = true;
    fade(&mut pair.lead, 0.2);
    fade(&mut pair.beside, 0.0);
    pair.run(20);
    pair.lead.act(Action::PauseCue(cue));
    pair.beside.act(Action::PauseCue(cue));
    pair.run(20);
    pair.join_quietly();
    pair.run(1000);
    assert!(pair.unlike().is_empty(), "{:?}", pair.unlike());
    assert_eq!(pair.repaired(), [Repaired::Moved]);
}

/// A file read a little faster is read ahead of what is heard. In a short loop its pass and place were told of two
/// different frames, a whole pass apart.
#[test]
fn a_short_loop_stays_with_the_other_one() {
    let looped = with_cue(sound("1", "len50.wav"), |cue| {
        let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
        sound.loop_mode = Repeat::Times(400);
    });
    let show = Show { cues: vec![looped], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(30));
    (pair.reports, pair.ppm) = (Some(250), 1000.0);
    pair.act(Action::Go);
    pair.run(8000);
    let offsets: Vec<f64> =
        pair.compared.iter().flat_map(|compared| &compared.offsets).map(|offset| offset.secs).collect();
    // From the 30 ms the GO took to where it has to be, without a jump.
    assert!(offsets.len() > 20 && offsets.iter().all(|secs| secs.abs() < 0.04), "{offsets:?}");
    assert!(offsets.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.01), "{offsets:?}");
    assert_eq!(pair.repaired(), []);
}

/// Drawn at the moment the playlist starts, the order comes when the other has begun by one of its own.
#[test]
fn an_order_that_comes_late_changes_the_item_that_plays() {
    let mut rig = Rig::new(vec![shuffled(Shuffle::PerStart, false)]);
    let cue = id_of(&rig, "1");
    rig.act(Action::Go);
    rig.run(20);
    let item = |rig: &Rig| active_state(rig, "1").unwrap().item.map(|item| (item.index, item.file)).unwrap();
    let own = rig.runner.order_of(cue).unwrap();
    let order: Vec<usize> = own.known_from(0).1.iter().map(|file| (file + 1) % 6).collect();
    let come = |rig: &mut Rig, files: &[usize]| {
        let did = Did::Drawn { cue, start: 1, count: 6, per_pass: false, from: 0, files: files.to_vec() };
        let (told, now) = (repair::told_next(rig, did), rig.now());
        rig.runner.obey(&told, now).unwrap();
        rig.run(10);
    };
    come(&mut rig, &order);
    assert_eq!((item(&rig), rig.active()), ((0, order[0]), vec!["1".to_owned()]));
    assert!(elapsed(&rig, "1") < 0.015, "from its start");
    let voice = rig.runner.voice_of(cue);
    come(&mut rig, &order);
    assert_eq!(rig.runner.voice_of(cue), voice, "it is the right one already");
    rig.run(60);
    assert_eq!(item(&rig), (1, order[1]));
}

/// A fade that is over there just before a pause gets to it is held here with next to nothing left. It was begun again
/// there with each report, and ended at once.
#[test]
fn a_fade_held_just_before_its_end_is_as_good_as_over() {
    let state = Delay { wet: 0.2, ..Delay::default() };
    let first = delayed("1");
    let effect = EffectCue {
        chain: vec![Effect::new(EffectKind::Delay(state))].into(),
        duration: 0.5,
        ..EffectCue::new(Targets::Cues([first.id].into()))
    };
    let mut pair = Pair::new(vec![first, control("2", CueKind::Effect(effect))]);
    pair.reports = Some(250);
    pair.act(Action::Go);
    pair.run(200);
    pair.act(Action::Go);
    pair.run(480);
    // (This one takes longer to get there than the GO did.)
    pair.way = Way::Constant(60);
    pair.act(Action::PauseAll);
    pair.run(2000);
    let fades = |rig: &Rig| rig.runner.state(rig.now()).fading.len();
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (1, 0));
    assert_eq!(pair.repaired(), []);
    pair.act(Action::ResumeAll);
    pair.agree_after(300);
    assert_eq!(fades(&pair.lead), 0);
}

/// Only what setting it right does not help is left as it is after a few times.
#[test]
fn what_comes_apart_again_is_set_right_each_time() {
    let mut pair = Pair::new(vec![sound("1", "len90000.wav")]);
    pair.reports = Some(250);
    let cue = pair.id("1");
    pair.act(Action::Go);
    pair.run(500);
    for time in 1..=5 {
        pair.beside.act(Action::PauseCue(cue));
        pair.run(3500);
        assert_eq!(pair.repaired(), vec![Repaired::Moved; time]);
        assert!(!active_state(&pair.beside, "1").unwrap().paused);
    }
}

/// Cues that start each other in a circle, several times over: which of them comes first changes each time one has come
/// round. Taken for one another, they were set right though nothing was wrong, and became fewer.
#[test]
fn circles_of_cues_all_go_on() {
    let (mut first, mut second) = (sound("1", "len9000.wav"), sound("2", "len9000.wav"));
    let starts = |cue: &Cue| {
        let start = StartStopCue::new(Targets::Cues([cue.id].into()), StartStopAction::Start);
        CueKind::StartStop(start)
    };
    second.follow = Follow::new(FollowWhen::AfterEnd { secs: 0.22 });
    first.kind = starts(&second);
    second.kind = CueKind::Wait(WaitCue { duration: 0.0 });
    let mut third = sound("3", "len9000.wav");
    third.kind = starts(&second);
    let (go, circles) = (first.id, 8);
    let show = Show { cues: vec![first, second, third], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(30));
    (pair.reports, pair.ppm) = (Some(250), 1000.0);
    for _ in 0..circles {
        pair.act(Action::StartCue(go));
        pair.run(30);
    }
    pair.run(50);
    let waits = |rig: &Rig| rig.runner.snapshot(rig.now()).timers.len();
    for _ in 0..200 {
        pair.run(10);
        assert_eq!((waits(&pair.lead), waits(&pair.beside)), (circles, circles), "at {}", pair.lead.ms);
        assert_eq!(pair.unlike(), Vec::<String>::new(), "at {}", pair.lead.ms);
    }
    assert_eq!(pair.repaired(), []);
    // All of them are set right at once.
    pair.beside.act(Action::StopAll);
    assert_eq!(waits(&pair.beside), 0);
    pair.run(700);
    assert_eq!((waits(&pair.beside), pair.repaired()), (circles, vec![Repaired::Next]));
}

/// Only the fade of an effect cue is gone, its effects are where they have to be. Brought back, it was over at once, as they
/// were not its own any more.
#[test]
fn a_fade_of_effects_that_is_brought_back_stays() {
    let first = delayed("1");
    let state = vec![Effect::new(EffectKind::Delay(Delay { wet: 0.2, ..Delay::default() }))].into();
    let effect =
        EffectCue { chain: state, duration: 3.0, ..EffectCue::new(Targets::Cues([first.id].into())) };
    let mut pair = Pair::new(vec![first, control("2", CueKind::Effect(effect))]);
    pair.reports = Some(250);
    let fades = |rig: &Rig| rig.runner.state(rig.now()).fading.len();
    pair.act(Action::Go);
    pair.run(200);
    pair.act(Action::Go);
    pair.run(500);
    pair.beside.runner.forget_fades();
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (1, 0));
    pair.run(900);
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (1, 1));
    assert_eq!(pair.repaired(), [Repaired::Fade]);
    pair.agree_after(2000);
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (0, 0));
}

/// A start at a time of an effect cue that moves what ran already and what the start brings: its fade was there twice, of
/// which only one was told, and what the other moved came to a standstill.
#[test]
fn an_effect_cue_a_start_at_a_time_goes_through_fades_only_once() {
    let (bed, second) = (delayed("1"), with_follow(delayed("2"), FollowWhen::After { secs: 0.1 }));
    let state = vec![Effect::new(EffectKind::Delay(Delay { wet: 0.2, ..Delay::default() }))].into();
    let targets = Targets::Cues([bed.id, second.id].into());
    let effect = EffectCue { chain: state, duration: 3.0, ..EffectCue::new(targets) };
    let mut pair = Pair::new(vec![bed, second, control("3", CueKind::Effect(effect))]);
    pair.reports = Some(250);
    for rig in [&mut pair.lead, &mut pair.beside] {
        know_lengths(rig, &["len9000.wav"]);
    }
    let fades = |rig: &Rig| rig.runner.state(rig.now()).fading.len();
    pair.act(Action::Go);
    pair.run(300);
    pair.act(Action::StartAt(pair.id("2"), 600));
    pair.run(200);
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (1, 1));
    pair.beside.runner.forget_fades();
    pair.run(900);
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (1, 1));
    assert_eq!(pair.repaired(), [Repaired::Fade]);
    assert!(pair.unlike().is_empty(), "{:?}", pair.unlike());
    pair.agree_after(2500);
    assert_eq!((fades(&pair.lead), fades(&pair.beside)), (0, 0));
    for number in ["1", "2"] {
        assert_eq!((wet(&pair.lead, number), wet(&pair.beside, number)), (0.2, 0.2), "{number}");
    }
}

/// What is left of the group fades out by a cue of its own, after which it is to go on: a fade by hand changes nothing one
/// hears, but calls that off.
#[test]
fn a_second_fade_of_the_last_cue_of_a_group_ends_its_course_on_both() {
    for press in [Action::FadeCue as fn(CueId) -> Action, Action::StopCue] {
        let inside = with_follow(sound("1.1", "len9000.wav"), FollowWhen::After { secs: 0.1 });
        let out = fade("1.2", Targets::Cues([inside.id].into()), VolumeAction::FadeOut, Some(0.8));
        let cues = vec![inside, out];
        let group = with_follow(group_of("1", GroupMode::Sequence, cues), FollowWhen::End);
        let mut pair = Pair::new(vec![group, sound("2", "len9000.wav")]);
        pair.act(Action::Go);
        pair.run(400);
        assert!(active_state(&pair.lead, "1.1").is_some());
        pair.act(press(pair.id("1.1")));
        pair.agree_after(1500);
        assert_eq!((pair.lead.active(), pair.beside.active()), (Vec::new(), Vec::new()));
    }
}

/// Short items with short gaps, started again much later on the other: one report finds an item that is missing, the next a
/// gap, each time of another step. Neither was there for two in a row, so it stayed steps behind.
#[test]
fn a_playlist_of_short_items_and_gaps_is_brought_back() {
    let list = with_cue(playlist("1", &["len60.wav"; 6], 0.04, true), |cue| {
        let CueKind::Playlist(list) = &mut cue.kind else { unreachable!() };
        list.shuffle = Shuffle::PerPass;
    });
    let mut pair = Pair::new(vec![list]);
    (pair.reports, pair.loads_at_once) = (Some(250), true);
    pair.run(20);
    pair.act(Action::Go);
    pair.run(1000);
    pair.beside.act(Action::StopAll);
    pair.run(110);
    pair.beside.act(Action::StartCue(pair.id("1")));
    pair.run(4000);
    let item =
        |rig: &Rig| active_state(rig, "1").and_then(|state| state.item).map(|item| (item.index, item.file));
    let mut same = 0;
    for _ in 0..200 {
        pair.run(10);
        same += u32::from(item(&pair.lead).is_some() && item(&pair.lead) == item(&pair.beside));
    }
    // (It is 30 ms later, and between the items there is nothing.)
    assert!(same > 40, "{same} of 200");
}

/// After a jump the voice beside is late by the way of the command and by what is read ahead, until it is shifted. A fade
/// its triggers start, longer than a pass of the loop, was meanwhile brought to where it is there: over before the next
/// trigger, it was started in the other passes from then on.
#[test]
fn what_a_late_voice_has_started_stays_as_late_until_it_is_shifted() {
    let bed = sound("1", "len90000.wav");
    let mut moves = with_second(
        fade("3", Targets::Cues([bed.id].into()), VolumeAction::FadeTo, Some(0.31)),
        SecondTrigger::Ignore,
    );
    // (To where it is already, so only when it runs is to be told apart.)
    if let CueKind::Volume(volume) = &mut moves.kind {
        volume.volume_db = Some(0.0);
    }
    let looped = with_cue(vamped("2", "len9000.wav", &[(2.0, 2.23)], &[]), |cue| {
        let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
        sound.marks = vec![triggers::starts(2.1, &moves)];
    });
    let show = Show { cues: vec![bed, looped, moves], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(50));
    (pair.reports, pair.ppm) = (Some(250), 1000.0);
    pair.act(Action::Go);
    pair.run(20_000);
    pair.act(Action::Go);
    pair.run(1000);
    let cue = pair.id("2");
    pair.control(Control::Position { cue, to: PositionTo::Absolute { secs: 2.0 } });
    pair.run(6000);
    assert!(!pair.repaired().contains(&Repaired::Fade), "{:?}", pair.repaired());
}

/// A time-stretched cue is read well ahead of what is heard, so a jump to where it is takes it back by that. Left out here, as
/// it was there already, it went on ahead by as much.
#[test]
fn a_stretched_cue_jumps_to_where_it_is_on_both() {
    let show = Show { cues: vec![with_speed(sound("1", "len900.wav"), 50.0, true, 0.0)], ..Show::default() };
    let mut pair = Pair::with(show, Way::Constant(0));
    let cue = pair.id("1");
    pair.act(Action::Go);
    pair.run(360);
    pair.control(Control::Position { cue, to: PositionTo::Absolute { secs: 0.18 } });
    pair.run(400);
    let (lead, beside) = (elapsed_in_file(&pair.lead), elapsed_in_file(&pair.beside));
    assert!((lead - beside).abs() < 0.03, "{lead} {beside}");
}

/// Where in its file the only voice is.
fn elapsed_in_file(rig: &Rig) -> f64 {
    rig.runner.snapshot(rig.now()).voices[0].at.secs
}

/// Paused a little elsewhere, a voice is started anew where it has to be, but not one whose file an edit has taken from its
/// cue. That was found again and again, with nothing to be done about it: it is shifted as soon as it goes on.
#[test]
fn a_paused_cue_without_its_file_is_brought_back_once_it_goes_on() {
    let show = Show { cues: vec![sound("1", "len9000.wav")], ..Show::default() };
    let mut pair = Pair::with(show.clone(), Way::Constant(100));
    pair.reports = Some(250);
    let (cue, voice) = (pair.id("1"), |pair: &Pair| pair.beside.runner.voice_of(pair.id("1")));
    pair.act(Action::Go);
    pair.run(200);
    let mut edited = show;
    edited.cues[0].kind = CueKind::Wait(WaitCue { duration: 0.0 });
    pair.set_show(edited);
    pair.run(110);
    let started = voice(&pair);
    // (The pause takes less long to get there than the GO did.)
    pair.way = Way::Constant(30);
    pair.act(Action::PauseCue(cue));
    pair.run(1500);
    let apart = |pair: &Pair| elapsed_in_file(&pair.lead) - elapsed_in_file(&pair.beside);
    assert!((0.05..0.15).contains(&apart(&pair)), "{}", apart(&pair));
    assert_eq!((pair.unlike(), pair.repaired()), (Vec::new(), Vec::new()));
    pair.act(Action::ResumeCue(cue));
    pair.run(3000);
    assert!(apart(&pair).abs() < 0.04, "{}", apart(&pair));
    assert_eq!(voice(&pair), started, "the same voice");
}

/// In a circle of cues without waits a playlist starts with each tick. One without files has no order to be drawn, but how often
/// it had started was never the same on both.
#[test]
fn a_circle_through_an_empty_playlist_is_the_same_on_both() {
    let empty = |cue: &mut Cue| {
        let CueKind::Playlist(list) = &mut cue.kind else { unreachable!() };
        list.shuffle = Shuffle::PerPass;
    };
    let list = with_cue(playlist("1", &[], 0.0, false), empty);
    let list = with_follow(list, FollowWhen::AfterEnd { secs: 0.01 });
    let back = go_to("2", Some(list.id), true);
    let mut pair = Pair::with(Show { cues: vec![list, back], ..Show::default() }, Way::Bursts);
    pair.reports = Some(250);
    pair.act(Action::Go);
    pair.run(100);
    let mut unlike = repair::Unlike::default();
    for _ in 0..200 {
        pair.run(10);
        assert!(!unlike.lasts(&mut pair, 250), "at {}", pair.lead.ms);
    }
    assert_eq!(pair.repaired(), []);
}

/// What follows a cue at a moment for which it is already set does so once. Brought a little closer to where it is on the
/// first, it was not known again, and each time round there were more.
#[test]
fn a_circle_whose_waits_are_brought_closer_does_not_double() {
    let group = with_follow(group_of("1", GroupMode::Sequence, Vec::new()), FollowWhen::End);
    let back = with_follow(go_to("2", Some(group.id), true), FollowWhen::After { secs: 0.45 });
    let last = control("3", CueKind::Wait(WaitCue { duration: 0.0 }));
    let mut pair = Pair::with(Show { cues: vec![group, back, last], ..Show::default() }, Way::Constant(30));
    (pair.reports, pair.ppm) = (Some(250), 1000.0);
    pair.act(Action::Go);
    let waits = |rig: &Rig| rig.runner.snapshot(rig.now()).timers.len();
    for _ in 0..300 {
        pair.run(10);
        let (lead, beside) = (waits(&pair.lead), waits(&pair.beside));
        assert!((1..=6).contains(&lead) && beside <= lead + 1, "at {}: {lead} {beside}", pair.lead.ms);
    }
    assert_eq!(pair.repaired(), []);
}

/// Three circles, one of which is at the end of the same wait with each report: that is over by the time the report is here.
/// Taken as missing, it was set once more, and one circle more went round from then on.
#[test]
fn a_wait_that_is_over_when_the_report_comes_is_not_set_again() {
    let first = with_cue(control("1", CueKind::Wait(WaitCue { duration: 0.0 })), |cue| {
        cue.follow = Follow::new(FollowWhen::AfterEnd { secs: 0.69 });
    });
    let back = with_cue(go_to("2", Some(first.id), true), |cue| cue.pre_wait = 0.06);
    let (go, show) = (first.id, Show { cues: vec![first, back], ..Show::default() });
    let waits =
        |pair: &Pair| [&pair.lead, &pair.beside].map(|rig| rig.runner.snapshot(rig.now()).timers.len());
    for ms in (10..=250).step_by(10) {
        let mut pair = Pair::with(show.clone(), Way::Constant(0));
        pair.run(ms);
        for _ in 0..3 {
            pair.act(Action::StartCue(go));
            pair.run(250);
        }
        // (Only the reports take their time, so the one beside is not behind.)
        (pair.way, pair.reports) = (Way::Constant(30), Some(250));
        pair.run(3000);
        assert_eq!((waits(&pair), pair.repaired()), ([3, 3], Vec::new()), "from {ms}");
        // One that is missing is still brought here, and none of the others twice.
        pair.deaf = true;
        pair.run(120);
        pair.act(Action::StartCue(go));
        pair.join_quietly();
        pair.run(3000);
        assert_eq!(waits(&pair), [4, 4], "from {ms}");
    }
}

/// Several circles of one GO, one of which is only on the one beside. Whenever another wait of the report was over here, the one
/// too many was taken as that come round again, and so was forgotten from one report to the next.
#[test]
fn a_circle_too_many_ends_among_others_of_its_go() {
    let first = with_cue(control("1", CueKind::Wait(WaitCue { duration: 0.0 })), |cue| {
        cue.follow = Follow::new(FollowWhen::AfterEnd { secs: 0.7 });
    });
    let back = go_to("2", Some(first.id), true);
    let (go, show) = (first.id, Show { cues: vec![first, back], ..Show::default() });
    let mut pair = Pair::with(show, Way::Constant(30));
    pair.act(Action::StartCue(go));
    pair.run(100);
    for (more, rig) in [(4, &mut pair.lead), (5, &mut pair.beside)] {
        let now = rig.now();
        let mut snapshot = rig.runner.snapshot(now);
        let wait = snapshot.timers[0].clone();
        snapshot.timers.extend((1..=more).map(|i| ToldTimer { left: 0.12 * f64::from(i), ..wait.clone() }));
        rig.runner.take_over_state(&snapshot, Duration::ZERO, now);
    }
    let waits =
        |pair: &Pair| [&pair.lead, &pair.beside].map(|rig| rig.runner.snapshot(rig.now()).timers.len());
    assert_eq!(waits(&pair), [5, 6]);
    pair.reports = Some(250);
    pair.run(1000);
    assert_eq!(waits(&pair), [5, 5]);
}

/// Vamps take the place of the loop, also if all of them lie before the start of the cue. Told without them, it went round and
/// round on the one that joined.
#[test]
fn a_cue_that_reaches_none_of_its_vamps_ends_on_one_that_joins() {
    let music = with_sound(sound("1", "len2500.wav"), |sound| {
        (sound.start, sound.end) = (0.4, Some(1.5));
        (sound.loop_mode, sound.vamps) = (Repeat::Forever, vec![Vamp { start: 0.1, end: 0.2 }]);
    });
    let mut pair = Pair::new(vec![music]);
    (pair.deaf, pair.loads_at_once) = (true, true);
    pair.act(Action::Go);
    pair.run(300);
    pair.join();
    pair.reports = Some(250);
    pair.run(400);
    assert_eq!((pair.beside.active(), pair.unlike()), (vec!["1".to_owned()], Vec::new()));
    pair.run(1000);
    assert!(pair.lead.active().is_empty() && pair.beside.active().is_empty());
}

/// The one beside heard of the end of a loop a pass too late, and an edit had taken the file from the cue meanwhile: with
/// nothing to start it anew from, the voice stayed where it was. It jumps.
#[test]
fn a_cue_without_its_file_jumps_to_where_it_is() {
    // (By the time it jumps, the first has come to neither of the triggers, or to the first one.)
    for (by, trigger) in [(0.3, None), (-0.3, None), (0.3, Some(1.4)), (-0.3, Some(1.1))] {
        let hit = with_second(sound("2", "len9000.wav"), SecondTrigger::Stop);
        let music = with_sound(sound("1", "len9000.wav"), |sound| {
            sound.marks = trigger.map(|at| triggers::starts(at, &hit)).into_iter().collect();
        });
        let show = Show { cues: vec![music, hit], ..Show::default() };
        let mut pair = Pair::with(show.clone(), Way::Constant(30));
        pair.loads_at_once = true;
        let cue = pair.id("1");
        pair.act(Action::Go);
        pair.run(600);
        let edited = with_sound(show.cues[0].clone(), |sound| sound.file = "len300.wav".into());
        pair.set_show(Show { cues: vec![edited, show.cues[1].clone()], ..show });
        pair.run(50);
        let voice = pair.beside.runner.voice_of(cue);
        let now = pair.beside.now();
        pair.beside.runner.control(Control::Position { cue, to: PositionTo::Relative { secs: by } }, now);
        pair.reports = Some(250);
        let mut hits = false;
        for _ in 0..130 {
            pair.run(10);
            // (Started twice, it would stop.)
            let runs = pair.beside.active().contains(&"2".to_owned());
            assert!(runs || !hits, "{by} at {}", pair.lead.ms);
            hits = runs;
        }
        let apart = elapsed_in_file(&pair.lead) - elapsed_in_file(&pair.beside);
        assert!(apart.abs() < 0.05, "{by} {trigger:?}: {apart}");
        assert_eq!(pair.beside.runner.voice_of(cue), voice, "the same voice");
        assert_eq!((pair.unlike(), hits), (Vec::new(), trigger.is_some()));
    }
}

/// None of its files can be read, so a playlist in a circle without waits starts with each tick, as one without files does.
#[test]
fn a_circle_through_a_playlist_that_cannot_play_is_the_same_on_both() {
    let list = with_cue(playlist("1", &["missing.wav"; 6], 0.0, false), |cue| {
        let CueKind::Playlist(list) = &mut cue.kind else { unreachable!() };
        list.shuffle = Shuffle::PerPass;
        cue.second_trigger = SecondTrigger::Restart;
        cue.follow = Follow::new(FollowWhen::Start);
    });
    let wait = control("2", CueKind::Wait(WaitCue { duration: 0.0 }));
    let wait = with_follow(wait, FollowWhen::AfterEnd { secs: 0.01 });
    let back = go_to("3", Some(list.id), true);
    let mut pair = Pair::with(Show { cues: vec![list, wait, back], ..Show::default() }, Way::Bursts);
    (pair.reports, pair.loads_at_once) = (Some(250), true);
    pair.run(20);
    pair.act(Action::Go);
    pair.run(100);
    let mut unlike = repair::Unlike::default();
    for _ in 0..200 {
        pair.run(10);
        assert!(!unlike.lasts(&mut pair, 250), "at {}", pair.lead.ms);
    }
    assert_eq!(pair.repaired(), []);
}

/// A circle that pauses a cue and has it go on in turn, with each tick: the one beside does so as much later as commands take,
/// so that it always seems to do the opposite. Nothing is repaired, and [`repair::Unlike`] knows better.
#[test]
fn a_circle_that_pauses_in_turn_is_the_same_on_both() {
    let music = with_second(sound("m", "len9000.wav"), SecondTrigger::Pause);
    // A short one that is sent back to its begin over and over, where it starts the music.
    let first =
        with_sound(sound("1", "len130.wav"), |sound| sound.marks = vec![triggers::starts(0.0, &music)]);
    let to = PositionTo::Relative { secs: -0.06 };
    let targets = Targets::Cues(vec![first.id]);
    let again = control("2", CueKind::Position(PositionCue { targets, to, crossfade_ms: 5.0 }));
    let mut first = first;
    let CueKind::Sound(sound) = &mut first.kind else { unreachable!() };
    sound.marks.push(triggers::starts(0.0, &again));
    let (circle, cues) = (first.id, vec![first, again, music]);
    let mut pair = Pair::with(Show { cues, ..Show::default() }, Way::Constant(30));
    (pair.reports, pair.loads_at_once) = (Some(250), true);
    pair.act(Action::StartCue(circle));
    pair.run(200);
    let (mut unlike, mut seems) = (repair::Unlike::default(), 0);
    for _ in 0..200 {
        pair.run(10);
        seems += usize::from(!pair.unlike().is_empty());
        assert!(!unlike.lasts(&mut pair, 250), "at {}", pair.lead.ms);
    }
    assert!(seems > 100, "{seems}");
    assert_eq!(pair.repaired(), []);
}
