//! Cues that triggers have of their own: they run as those of the list do, without being in it.

use super::*;

/// A trigger with a cue of its own. (With a number, which it has none of in a show, tests can name it.)
pub(in crate::tests) fn has(at: f64, cue: Cue) -> Mark {
    Mark::trigger(at, Some(CueStart::Own(Box::new(cue))))
}

fn all_of(number: &str, cues: Vec<Cue>) -> Cue {
    group_of(number, GroupMode::All, cues)
}

#[test]
fn it_begins_on_its_frame_alone_or_in_a_group() {
    for length in LENGTHS {
        let group = all_of("3", vec![right("4", "len50.wav"), right("5", "len60.wav")]);
        let next = right("6", "len50.wav");
        let nested = left("2", "len300.wav", vec![starts(0.2, &next)]);
        let marks = vec![has(0.7, group), has(0.345, right("7", "len50.wav")), has(0.5, nested)];
        let mut rig = Rig::new(vec![left("1", "len1000.wav", marks), next]);
        // All that comes is there in time, though only the first is at the playhead.
        for number in ["1", "2", "4", "5", "6", "7"] {
            let id = id_of(&rig, number);
            rig.wait_armed(id);
        }
        rig.act(Action::Go);
        // (What the nested one starts at 700 sounds along with the group.)
        assert_eq!(begins(&mut rig, 1100, length), [345, 700], "callbacks of {length}");
        assert_eq!(rig.runner.take_notices(), []);
        assert!(rig.runner.is_idle(), "{:?}", rig.active());
    }
}

/// In a loop it is started again on each pass: its second trigger decides, as for any cue.
#[test]
fn it_goes_by_its_second_trigger() {
    let run = |second: SecondTrigger, ms: u64| {
        let hit = with_second(right("2", "len900.wav"), second);
        let music = left("1", "len400.wav", vec![has(0.1, hit)]);
        let mut rig = armed(vec![with_sound(music, |s| s.loop_mode = Repeat::Times(2))]);
        rig.act(Action::Go);
        rig.run(ms);
        rig
    };
    assert_eq!(run(SecondTrigger::Stop, 520).active(), ["1"]);
    assert_eq!(paused(&run(SecondTrigger::Pause, 520)), [false, true]);
    assert!((elapsed(&run(SecondTrigger::Ignore, 600), "2") - 0.5).abs() < 0.011);
    assert!((elapsed(&run(SecondTrigger::Restart, 600), "2") - 0.1).abs() < 0.011);
}

/// It belongs to the GO of its cue, which it does not prolong; an oops takes back both.
#[test]
fn it_is_of_the_go_of_its_cue() {
    let setup = || {
        let hit = with_others(right("2", "len900.wav"), effect(OthersAction::FadeOut, 0.0));
        let music = with_follow(left("1", "len500.wav", vec![has(0.3, hit)]), FollowWhen::End);
        let mut rig = armed(vec![music, sound("3", "len300.wav")]);
        rig.act(Action::Go);
        rig.run(400);
        assert_eq!(sorted(rig.active()), ["1", "2"]);
        assert!(active_state(&rig, "1").unwrap().fading_out.is_none());
        rig
    };
    let mut rig = setup();
    rig.run(150);
    assert_eq!(sorted(rig.active()), ["2", "3"]);
    let mut rig = setup();
    rig.runner.set_settings(LocalSettings { panic_fade: 0.2, ..rig.runner.settings().clone() });
    rig.act(Action::Oops);
    rig.run(300);
    assert!(rig.runner.is_idle(), "{:?}", rig.active());
    assert_eq!(rig.runner.playhead_cue(), Some(id_of(&rig, "1")));
}

/// What acts on cues does so for own ones, both ways, and a stop of the music leaves them: they are beside it.
#[test]
fn own_cues_act_on_their_cue_and_can_be_acted_on() {
    let hit = right("2", "len900.wav");
    let hit_id = hit.id;
    let mut music = left("1", "len1000.wav", Vec::new());
    let mut fade = fade("3", Targets::Cues(vec![music.id]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(f) = &mut fade.kind {
        f.volume_db = Some(-20.0);
    }
    let stop = stop_cue("4", Targets::Cues(vec![hit_id]));
    if let CueKind::Sound(s) = &mut music.kind {
        s.marks = vec![has(0.1, hit), has(0.2, fade), has(0.6, stop)];
    }
    let mut rig = armed(vec![music]);
    rig.act(Action::Go);
    rig.run(400);
    assert!((level_of(&rig, "1") + 20.0).abs() < 0.1);
    assert_eq!(sorted(rig.active()), ["1", "2"]);
    rig.run(230);
    assert_eq!(rig.active(), ["1"]);

    let mut rig = armed(rig.runner.show().cues.clone());
    rig.act(Action::Go);
    rig.run(400);
    let first = id_of(&rig, "1");
    rig.act(Action::StopCue(first));
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    assert_eq!(rig.runner.running_roots(), [hit_id]);
    rig.act(Action::StopCue(hit_id));
    rig.run(20);
    assert!(rig.runner.is_idle());
}

/// An edit of it counts for the next start, its level at once; one that went with its trigger plays on, but is not
/// started any more.
#[test]
fn it_follows_edits() {
    let hit = right("2", "len900.wav");
    let id = hit.id;
    let marks = vec![has(0.1, hit), has(0.5, right("3", "len50.wav"))];
    let mut rig = armed(vec![left("1", "len1000.wav", marks)]);
    rig.act(Action::Go);
    rig.run(200);
    let louder = |show: &Show, db: f64| {
        let mut music = show.cues[0].clone();
        music.change_triggers(&mut |trigger| {
            let own = trigger.own_cue_mut().filter(|own| own.id == id);
            if let Some(CueKind::Sound(sound)) = own.map(|own| &mut own.kind) {
                sound.volume_db = db;
            }
        });
        music
    };
    let dragged = louder(rig.runner.show(), -12.0);
    assert!(rig.runner.live_edit(dragged));
    rig.run(50);
    assert!((level_of(&rig, "2") + 12.0).abs() < 0.1);
    let show = Show { cues: vec![louder(rig.runner.show(), -6.0)], ..rig.runner.show().clone() };
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_of(&rig, "2") + 6.0).abs() < 0.1);
    edit_sound(&mut rig, "1", |s| s.marks.clear());
    rig.run(250);
    let playing = rig.runner.state(rig.now()).active;
    assert_eq!(
        playing.iter().map(|active| active.cue).collect::<Vec<_>>(),
        [cue_id(&rig, "1"), id],
        "what plays goes on, and the other is not started"
    );
}

/// Of one that cannot be played it is told whose trigger it belongs to.
#[test]
fn a_notice_names_it_by_its_cue() {
    let hit = Cue { title: "Thunder".into(), ..right("", "missing.wav") };
    let mut rig = Rig::new(vec![left("1", "len500.wav", vec![has(0.1, hit)])]);
    let music = cue_id(&rig, "1");
    rig.wait_armed(music);
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(rig.active(), ["1"]);
    let told = rig.runner.take_notices();
    let of = Some(Box::new(number("1")));
    let named = |notice: &Notice| matches!(notice, Notice::CueFailed { cue, .. } if cue.title == "Thunder" && cue.trigger_of == of);
    assert!(told.iter().any(named), "{told:?}");
}

/// A circle through an own cue ends as any without time.
#[test]
fn a_circle_through_it_is_broken_off() {
    let mut music = left("1", "len1000.wav", Vec::new());
    let again = control("2", CueKind::GoTo(GoToCue { target: Some(music.id), start: true }));
    if let CueKind::Sound(s) = &mut music.kind {
        s.marks = vec![has(0.0, again)];
    }
    let music = with_second(music, SecondTrigger::Restart);
    let mut rig = armed(vec![music]);
    rig.act(Action::Go);
    rig.run(2000);
    let told = rig.runner.take_notices();
    assert!(told.iter().any(|notice| matches!(notice, Notice::StartLoop { .. })), "{told:?}");
    assert!(rig.runner.is_idle() || rig.active() == ["1"], "{:?}", rig.active());
}

/// Loaded at a time it is where it would be, or yet to come.
#[test]
fn a_load_at_a_time_reckons_with_it() {
    for (ms, running) in [(150, vec!["1"]), (450, vec!["1", "2"])] {
        let group = all_of("3", vec![right("4", "len300.wav")]);
        let marks = vec![has(0.2, right("2", "len600.wav")), has(0.6, group)];
        let mut rig = armed(vec![left("1", "len1000.wav", marks)]);
        know_lengths(&mut rig, &["len1000.wav", "len600.wav", "len300.wav"]);
        let first = cue_id(&rig, "1");
        rig.act(Action::LoadAt(first, ms));
        assert_eq!(sorted(rig.active()), running, "loaded at {ms}");
        rig.act(Action::Go);
        rig.run(700 - ms);
        assert_eq!(sorted(rig.active()), ["1", "2", "4"], "loaded at {ms}");
        assert!((elapsed(&rig, "2") - 0.5).abs() < 0.03, "{}", elapsed(&rig, "2"));
        assert!((elapsed(&rig, "4") - 0.1).abs() < 0.03, "{}", elapsed(&rig, "4"));
    }
}

/// It can act on the cue that has it, from a group as well, and only on that one.
#[test]
fn it_acts_on_the_cue_with_its_trigger() {
    let of = || Targets::Trigger(TriggerKeyword::Trigger);
    let mut quieter = fade("2", of(), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(volume) = &mut quieter.kind {
        volume.volume_db = Some(-20.0);
    }
    let music =
        left("1", "len1000.wav", vec![has(0.3, quieter), has(0.6, all_of("3", vec![stop_cue("4", of())]))]);
    let other = with_follow(sound("5", "len2500.wav"), FollowWhen::Start);
    let mut rig = armed(vec![other, music]);
    rig.act(Action::Go);
    rig.run(500);
    assert!((level_of(&rig, "1") + 20.0).abs() < 0.1, "{}", level_of(&rig, "1"));
    assert!(level_of(&rig, "5").abs() < 0.1, "{}", level_of(&rig, "5"));
    rig.run(200);
    assert_eq!(rig.active(), ["5"]);
}
