//! Levels, pan and rate: the show's limits, live edits, cues and controls that move them.

use super::*;

#[test]
fn fade_cue_uses_target_fade_time_and_fade_to_keeps_running() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.fade_out = 0.1;
    }
    let mut f = fade("2", Targets::All(AllKeyword::All), VolumeAction::FadeTo, None);
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    let state = rig.runner.state(rig.now());
    assert_eq!(state.active.len(), 1);
    assert!((state.active[0].level_db + 20.0).abs() < 0.1, "{}", state.active[0].level_db);
}

#[test]
fn volume_edit_applies_to_running_cue() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = -12.0);
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn fade_to_target_stays_absolute_after_volume_edit() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.1));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = -6.0);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(200);
    assert!((level_db(&rig) + 20.0).abs() < 0.01, "{}", level_db(&rig));
}

#[test]
fn fade_to_on_a_cue_edited_to_silence_is_not_too_loud_later() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.volume_db = SILENCE_DB);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert!(level_db(&rig) < -100.0, "still silent: {}", level_db(&rig));
    edit_sound(&mut rig, "1", |s| s.volume_db = 0.0);
    rig.run(50);
    assert!((level_db(&rig) + 10.0).abs() < 0.01, "the fade target, not +24 dB: {}", level_db(&rig));
}

#[test]
fn level_limits_cap_and_silence_cue_volumes() {
    let mut loud = sound("1", "len5000.wav");
    let mut quiet = sound("2", "len5000.wav");
    if let (CueKind::Sound(l), CueKind::Sound(q)) = (&mut loud.kind, &mut quiet.kind) {
        l.volume_db = 20.0;
        // At the minimum: silent, whatever the normalization adds.
        (q.volume_db, q.normalize_db) = (-60.0, Some(30.0));
    }
    let mut rig = Rig::new(vec![loud, quiet]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) - 6.0).abs() < 0.01, "capped at +6: {}", level_db(&rig));
    edit_sound(&mut rig, "1", |s| s.volume_db = -70.0);
    rig.act(Action::Go);
    rig.run(50);
    let state = rig.runner.state(rig.now());
    assert!(state.active[1].level_db < -100.0, "{}", state.active[1].level_db);
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    assert!(out.iter().all(|s| s.abs() < 1e-5), "both silent: {out:?}");
}

#[test]
fn decibel_end_fade_falls_evenly_to_the_show_minimum() {
    let mut cue = sound("1", "len3000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.fade_out, s.end_fade, s.curves) = (2.0, true, FadeCurves::both(FadeCurve::DECIBEL));
    }
    let mut rig = Rig::new(vec![cue]);
    let mut show = rig.runner.show().clone();
    show.level_limits.min_db = -40.0;
    rig.runner.set_show(show);
    rig.act(Action::Go);
    // Positions come every 10 ms: the level seen lags by up to one report.
    rig.run(2000);
    assert!((level_db(&rig) + 20.0).abs() < 0.5, "halfway to −40 dB: {}", level_db(&rig));
    rig.run(500);
    assert!((level_db(&rig) + 30.0).abs() < 0.5, "{}", level_db(&rig));
}

#[test]
fn normalization_offset_adds_to_the_volume() {
    let mut cue = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![cue.id]), VolumeAction::FadeTo, Some(0.05));
    if let (CueKind::Sound(s), CueKind::Volume(fc)) = (&mut cue.kind, &mut f.kind) {
        (s.volume_db, s.normalize_db) = (-3.0, Some(-5.0));
        fc.volume_db = Some(-10.0);
    }
    let mut rig = Rig::new(vec![cue, f]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 8.0).abs() < 0.01, "{}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(100);
    assert!((level_db(&rig) + 15.0).abs() < 0.01, "fade target plus offset: {}", level_db(&rig));
}

#[test]
fn normalizing_a_running_cue_changes_its_level() {
    let mut cue = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -3.0;
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Go);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "{}", level_db(&rig));
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Sound(s)) = show.cue_mut(id).map(|c| &mut c.kind) {
        s.normalize_db = Some(-5.0);
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 8.0).abs() < 0.01, "{}", level_db(&rig));
    let mut show = rig.runner.show().clone();
    if let Some(CueKind::Sound(s)) = show.cue_mut(id).map(|c| &mut c.kind) {
        s.normalize_db = None;
    }
    rig.runner.set_show(show);
    rig.run(50);
    assert!((level_db(&rig) + 3.0).abs() < 0.01, "offset removed: {}", level_db(&rig));
}

#[test]
fn fade_to_below_the_minimum_is_silence() {
    let target = sound("1", "len5000.wav");
    let mut f = fade("2", Targets::Cues(vec![target.id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(fc) = &mut f.kind {
        fc.volume_db = Some(-65.0);
    }
    let mut rig = Rig::new(vec![target, f]);
    rig.act(Action::Go);
    rig.run(50);
    rig.act(Action::Go);
    rig.run(100);
    assert_eq!(rig.active(), ["1"], "fade to keeps it running");
    assert!(level_db(&rig) < -100.0, "{}", level_db(&rig));
}

#[test]
fn pan_edit_applies_to_running_cue() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    rig.act(Action::Go);
    rig.run(50);
    edit_sound(&mut rig, "1", |s| s.pan = -1.0);
    rig.run(50);
    let mut out = vec![0.0; 2];
    rig.mixer.process(&mut out);
    assert_eq!(out, [0.5, 0.0]);
}

#[test]
fn live_edit_applies_to_running_cue_until_set_show() {
    let mut rig = Rig::new(vec![sound("1", "len5000.wav")]);
    let saved = rig.runner.show().clone();
    rig.act(Action::Go);
    rig.run(50);
    let mut cue = saved.cues[0].clone();
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -12.0;
    }
    assert!(rig.runner.live_edit(cue));
    rig.run(50);
    assert!((level_db(&rig) + 12.0).abs() < 0.01, "{}", level_db(&rig));
    // The committed show (here: the edit given up) replaces the live one.
    rig.runner.set_show(saved);
    rig.run(50);
    assert!(level_db(&rig).abs() < 0.01, "{}", level_db(&rig));
    assert!(!rig.runner.live_edit(sound("2", "len5000.wav")), "no such cue");
}

#[test]
fn live_edit_reaches_running_linked_cues() {
    let link = Some(jq_show::LinkId::new());
    let (mut a, mut b) = (sound("1", "len5000.wav"), sound("2", "len5000.wav"));
    (a.link, b.link) = (link, link);
    let mut rig = Rig::new(vec![a, b]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(50);
    let mut cue = rig.runner.show().cues[0].clone();
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = -12.0;
    }
    assert!(rig.runner.live_edit(cue));
    rig.run(50);
    let levels: Vec<f32> = rig.runner.state(rig.now()).active.iter().map(|a| a.level_db).collect();
    assert_eq!(levels.len(), 2);
    assert!(levels.iter().all(|l| (l + 12.0).abs() < 0.01), "{levels:?}");
}

#[test]
fn needed_channels_cover_busses_and_main_preview() {
    let mut settings = LocalSettings::default();
    assert_eq!(settings.needed_channels(), 2);
    settings.set_pair("main", 3);
    assert_eq!(settings.needed_channels(), 4);
    settings.preview_channel = Some(7);
    assert_eq!(settings.needed_channels(), 8, "a preview pair on the main device counts");
    settings.preview_device = Some("other".into());
    assert_eq!(settings.needed_channels(), 4, "a preview on its own device does not");
}

#[test]
fn pan_cue_moves_over_its_time_and_follows_at_the_end() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![
        target,
        with_follow(pan_cue("2", Targets::Cues(vec![id]), -1.0, 0.2), FollowWhen::End),
        sound("3", "len5000.wav"),
    ]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(100);
    let [_, r] = frame(&mut rig);
    assert!((r - 0.25).abs() < 0.02, "halfway: {r}");
    assert_eq!(rig.active(), ["1"]);
    rig.run(150);
    assert_eq!(rig.active(), ["1", "3"]);
    let state = rig.runner.state(rig.now());
    assert!(state.fading.is_empty());
}

#[test]
fn a_paused_pan_cue_holds_the_pan_move() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let pan = pan_cue("2", Targets::Cues(vec![id]), -1.0, 1.0);
    let pan_id = pan.id;
    let mut rig = Rig::new(vec![target, pan]);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(pan_id));
    rig.run(500);
    let [l, r] = frame(&mut rig);
    assert!(l == 0.5 && (r - 0.25).abs() < 0.03, "held halfway: {r}");
    rig.act(Action::ResumeCue(pan_id));
    rig.run(600);
    assert_eq!(frame(&mut rig), [0.5, 0.0]);
}

#[test]
fn reset_cue_brings_level_and_pan_back() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut down = fade("2", Targets::Cues(vec![id]), VolumeAction::FadeTo, Some(0.05));
    if let CueKind::Volume(f) = &mut down.kind {
        f.volume_db = Some(-20.0);
    }
    let mut rig = Rig::new(vec![
        target,
        down,
        pan_cue("3", Targets::Cues(vec![id]), -1.0, 0.0),
        control("4", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.1 })),
    ]);
    for _ in 0..3 {
        rig.act(Action::Go);
        rig.run(100);
    }
    assert!((level_db(&rig) + 20.0).abs() < 0.1, "{}", level_db(&rig));
    rig.act(Action::Go);
    rig.run(50);
    assert!(!rig.runner.state(rig.now()).fading.is_empty(), "shown while it moves");
    rig.run(100);
    assert!(level_db(&rig).abs() < 0.1, "{}", level_db(&rig));
    assert_eq!(frame(&mut rig), [0.5, 0.5]);
}

#[test]
fn remote_volume_can_be_relative_to_the_current_level() {
    let target = sound("1", "len5000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.act(Action::Go);
    rig.run(20);
    let now = rig.now();
    rig.runner.control(Control::Volume { cue: id, db: -10.0, fade: 0.0, relative: false }, now);
    rig.run(50);
    rig.runner.control(Control::Volume { cue: id, db: -6.0, fade: 0.0, relative: true }, now);
    rig.run(50);
    assert!((level_db(&rig) + 16.0).abs() < 0.1, "{}", level_db(&rig));
}

/// Volume, pan and rate cues that go by a step: from where each target is, within its range, again each time.
#[test]
fn step_cues_change_by_a_step_each_time() {
    let target = sound("1", "len10000.wav");
    let hit = || Targets::Cues(vec![target.id]);
    let mut volume = fade("2", hit(), VolumeAction::FadeBy, Some(0.0));
    let mut pan = pan_cue("3", hit(), 0.25, 0.0);
    let mut rate = rate_cue("4", hit(), Some(-10.0), Some(5.0), 0.0);
    if let CueKind::Volume(c) = &mut volume.kind {
        c.volume_db = Some(-6.0);
    }
    if let CueKind::Pan(c) = &mut pan.kind {
        c.relative = true;
    }
    if let CueKind::Rate(c) = &mut rate.kind {
        c.relative = true;
    }
    let steps = [volume.id, pan.id, rate.id];
    let mut rig = Rig::new(vec![target.clone(), volume, pan, rate]);
    rig.act(Action::Go);
    rig.run(20);
    for times in 1..=3 {
        steps.iter().for_each(|id| rig.act(Action::StartCue(*id)));
        rig.run(500);
        let times = f64::from(times);
        let a = active_state(&rig, "1").unwrap();
        assert!((f64::from(a.level_db) + 6.0 * times).abs() < 0.1, "{a:?}");
        assert!((f64::from(a.pan) - 0.25 * times).abs() < 0.01, "{a:?}");
        assert!((f64::from(a.rate) - (100.0 - 10.0 * times)).abs() < 0.1, "{a:?}");
        assert!((f64::from(a.transpose) - (5.0 * times).min(12.0)).abs() < 0.01, "{a:?}");
    }
    // Fading out to a stop it is left alone.
    rig.runner.take_notices();
    rig.act(Action::FadeCue(target.id));
    rig.act(Action::StartCue(steps[0]));
    assert_eq!(
        rig.runner.take_notices(),
        [Notice::FadingNoEffect { cue: number("1"), ignores: FadingIgnores::FadeByStep }]
    );
}

#[test]
fn step_actions_move_level_pan_and_rate_by_the_settings() {
    let target = sound("1", "len10000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    let settings = LocalSettings {
        volume_step_db: 3.0,
        pan_step: 0.25,
        rate_step: 5.0,
        ..rig.runner.settings().clone()
    };
    rig.runner.set_settings(settings);
    rig.act(Action::Go);
    rig.run(20);
    rig.act(Action::VolumeDown(id));
    rig.act(Action::VolumeDown(id));
    rig.act(Action::VolumeUp(id));
    rig.run(100);
    assert!((level_db(&rig) + 3.0).abs() < 0.1, "{}", level_db(&rig));
    for _ in 0..5 {
        rig.act(Action::PanRight(id));
    }
    rig.act(Action::PanLeft(id));
    rig.run(100);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.pan - 0.75).abs() < 0.01, "clamped at 1, then one step back: {a:?}");
    rig.act(Action::RateDown(id));
    rig.act(Action::RateDown(id));
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 90.0).abs() < 0.01);
}

#[test]
fn volume_steps_count_from_the_minimum_level() {
    let target = sound("1", "len10000.wav");
    let id = target.id;
    let mut rig = Rig::new(vec![target]);
    rig.runner.set_settings(LocalSettings { volume_step_db: 3.0, ..rig.runner.settings().clone() });
    rig.act(Action::Go);
    rig.run(20);
    let volume = |rig: &mut Rig, db: f64, relative: bool| {
        let now = rig.now();
        rig.runner.control(Control::Volume { cue: id, db, fade: 0.0, relative }, now);
        rig.run(50);
        level_db(rig)
    };
    // Faded to silence: the first step up is heard, the minimum being −60 dB.
    assert!(volume(&mut rig, f64::NEG_INFINITY, false) < -100.0);
    rig.act(Action::VolumeUp(id));
    rig.run(50);
    assert!((level_db(&rig) + 57.0).abs() < 0.1, "{}", level_db(&rig));
    // Further down than the minimum: silent, and one step up is heard again.
    for _ in 0..5 {
        rig.act(Action::VolumeDown(id));
    }
    rig.run(50);
    assert!(level_db(&rig) < -100.0, "{}", level_db(&rig));
    rig.act(Action::VolumeUp(id));
    rig.run(50);
    assert!((level_db(&rig) + 57.0).abs() < 0.1, "{}", level_db(&rig));
    // The same for remote control, also in one large step.
    assert!(volume(&mut rig, -200.0, true) < -100.0);
    assert!((volume(&mut rig, 10.0, true) + 50.0).abs() < 0.1);
}

#[test]
fn the_state_follows_the_pan_as_it_moves() {
    let mut target = sound("1", "len5000.wav");
    if let CueKind::Sound(s) = &mut target.kind {
        s.pan = 0.3;
    }
    let id = target.id;
    let mut rig = Rig::new(vec![target, pan_cue("2", Targets::Cues(vec![id]), -1.0, 1.0)]);
    rig.act(Action::Go);
    rig.run(20);
    let pan = |rig: &Rig| rig.runner.state(rig.now()).active[0].pan;
    assert!((pan(&rig) - 0.3).abs() < 1e-6, "{}", pan(&rig));
    rig.act(Action::Go);
    rig.run(500);
    assert!((pan(&rig) + 0.35).abs() < 0.05, "halfway: {}", pan(&rig));
    rig.run(600);
    assert!((pan(&rig) + 1.0).abs() < 1e-6, "{}", pan(&rig));
}

#[test]
fn remaining_time_is_real_time_at_the_rate() {
    let mut rig = Rig::new(vec![with_speed(sound("1", "len10000.wav"), 50.0, false, 0.0)]);
    rig.act(Action::Go);
    rig.run(2000);
    let a = active_state(&rig, "1").unwrap();
    // 10 s of file at 50 % last 20 s; 2 s are gone.
    assert!((a.remaining.unwrap() - 18.0).abs() < 0.05, "{:?}", a.remaining);
    assert!((a.elapsed - 2.0).abs() < 0.02);
    assert_eq!(a.rate, 50.0);
    assert_eq!(a.transpose, 0.0);
}

#[test]
fn before_end_counts_real_time_at_the_rate() {
    let first = with_follow(
        with_speed(sound("1", "len4000.wav"), 50.0, false, 0.0),
        FollowWhen::BeforeEnd { secs: 2.0 },
    );
    let mut rig = Rig::new(vec![first, sound("2", "len200.wav")]);
    rig.act(Action::Go);
    // 4 s of file last 8 s: the next cue comes after 6 s.
    rig.run(5900);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert_eq!(rig.active(), ["1", "2"]);
}

#[test]
fn rate_cue_moves_the_rate_and_the_remaining_time_follows() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), Some(50.0), None, 0.0)]);
    rig.act(Action::Go);
    rig.run(1000);
    rig.act(Action::Go);
    rig.run(1000);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 50.0).abs() < 0.1, "{}", a.rate);
    // 1 s at 100 %, then 1 s at 50 %: 8.5 s of file left, 17 s at 50 %
    // (the pitch is kept: the switch to the stretcher delays the change a
    // little).
    assert!((a.remaining.unwrap() - 17.0).abs() < 0.2, "{:?}", a.remaining);
}

#[test]
fn rate_cue_with_transposition_only_keeps_the_rate() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), None, Some(3.0), 0.5)]);
    rig.act(Action::Go);
    rig.run(100);
    rig.act(Action::Go);
    rig.run(1000);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!(a.rate, 100.0);
    assert!((a.transpose - 3.0).abs() < 0.01, "{}", a.transpose);
    let notices = rig.runner.take_notices();
    assert!(!notices.iter().any(|n| matches!(n, Notice::TooManyStretchers { .. })), "{notices:?}");
}

#[test]
fn rate_cue_on_a_varispeed_cue_moves_the_pitch_along() {
    let song = with_speed(sound("1", "len10000.wav"), 100.0, false, 0.0);
    let id = song.id;
    let mut rig = Rig::new(vec![song, rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 0.2)]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01);
    // The pitch follows the rate: no transposition beyond it.
    assert_eq!(a.transpose, 0.0);
}

#[test]
fn rate_cue_follows_after_its_duration() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let cue = with_follow(rate_cue("2", Targets::Cues(vec![id]), Some(80.0), None, 2.0), FollowWhen::End);
    let mut rig = Rig::new(vec![song, cue, sound("3", "len200.wav")]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(1900);
    assert_eq!(rig.active(), ["1"]);
    rig.run(200);
    assert_eq!(rig.active(), ["1", "3"]);
}

#[test]
fn a_paused_rate_cue_holds_the_rate() {
    let song = with_speed(sound("1", "len10000.wav"), 100.0, false, 0.0);
    let id = song.id;
    let rate = rate_cue("2", Targets::Cues(vec![id]), Some(50.0), None, 1.0);
    let rate_id = rate.id;
    let mut rig = Rig::new(vec![song, rate]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    rig.act(Action::PauseCue(rate_id));
    rig.run(1000);
    let held = active_state(&rig, "1").unwrap().rate;
    assert!((held - 75.0).abs() < 2.0, "{held}");
    assert!(!active_state(&rig, "1").unwrap().paused, "the target plays on");
    rig.act(Action::ResumeCue(rate_id));
    rig.run(1000);
    assert_eq!(active_state(&rig, "1").unwrap().rate, 50.0);
}

#[test]
fn reset_brings_the_rate_back() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        rate_cue("2", Targets::Cues(vec![id]), Some(70.0), Some(-2.0), 0.0),
        control("3", CueKind::Reset(ResetCue { targets: Targets::Cues(vec![id]), duration: 0.1 })),
    ]);
    rig.act(Action::Go);
    rig.act(Action::Go);
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 70.0).abs() < 0.01);
    rig.act(Action::Go);
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert_eq!((a.rate, a.transpose), (100.0, 0.0));
}

#[test]
fn rate_edit_applies_to_the_running_cue_only_where_it_changed() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![
        song,
        sound("2", "len10000.wav"),
        rate_cue("3", Targets::Cues(vec![id]), Some(60.0), None, 0.0),
    ]);
    rig.act(Action::Go);
    rig.run(100);
    let rate_id = rig.runner.show().cues[2].id;
    rig.act(Action::StartCue(rate_id));
    rig.run(100);
    // An edit at another cue leaves the rate cue's work alone.
    edit_sound(&mut rig, "2", |s| s.volume_db = -3.0);
    rig.run(200);
    assert!((active_state(&rig, "1").unwrap().rate - 60.0).abs() < 0.01);
    // Keeping the pitch on the cue itself keeps the rate the rate cue set.
    edit_sound(&mut rig, "1", |s| s.speed.transpose = 2.0);
    rig.run(200);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 60.0).abs() < 0.01, "{}", a.rate);
    assert!((a.transpose - 2.0).abs() < 0.01, "{}", a.transpose);
    // Its own rate replaces the rate cue's.
    edit_sound(&mut rig, "1", |s| s.speed.rate = 90.0);
    rig.run(200);
    assert!((active_state(&rig, "1").unwrap().rate - 90.0).abs() < 0.01);
}

#[test]
fn too_many_stretched_cues_play_varispeed_and_warn() {
    let cues: Vec<Cue> =
        (1..=5).map(|n| with_speed(sound(&n.to_string(), "len5000.wav"), 90.0, true, 0.0)).collect();
    let mut rig = Rig::new(cues);
    for _ in 0..5 {
        rig.act(Action::Go);
    }
    rig.run(100);
    let warnings: Vec<Notice> = rig
        .runner
        .take_notices()
        .into_iter()
        .filter(|n| matches!(n, Notice::TooManyStretchers { .. }))
        .collect();
    assert_eq!(warnings, [Notice::TooManyStretchers { cue: number("5") }]);
}

#[test]
fn remote_rate_is_clamped_and_can_be_relative() {
    let song = sound("1", "len10000.wav");
    let id = song.id;
    let mut rig = Rig::new(vec![song]);
    rig.act(Action::Go);
    rig.run(100);
    let now = rig.now();
    let rate =
        |rate, relative| Control::Rate { cue: id, rate: Some(rate), transpose: None, relative, fade: 0.0 };
    rig.runner.control(rate(200.0, false), now);
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 150.0).abs() < 0.01);
    rig.runner.control(rate(90.0, false), rig.now());
    rig.runner.control(rate(-10.0, true), rig.now());
    rig.run(500);
    assert!((active_state(&rig, "1").unwrap().rate - 80.0).abs() < 0.01);
    let transpose = Control::Rate { cue: id, rate: None, transpose: Some(-5.0), relative: false, fade: 0.0 };
    rig.runner.control(transpose, rig.now());
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01 && (a.transpose + 5.0).abs() < 0.01, "{a:?}");
    // In steps, too; those beyond the range do not count on the way back.
    for step in [2.0, 20.0, -1.0] {
        let step = Control::Rate { cue: id, rate: None, transpose: Some(step), relative: true, fade: 0.0 };
        rig.runner.control(step, rig.now());
    }
    rig.run(500);
    let a = active_state(&rig, "1").unwrap();
    assert!((a.rate - 80.0).abs() < 0.01 && (a.transpose - 11.0).abs() < 0.01, "{a:?}");
}
