//! Rare moments in which the one beside came to something else for good, each found by the random shows of `anything.rs`.

use super::*;
use crate::mirror::Repaired;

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
