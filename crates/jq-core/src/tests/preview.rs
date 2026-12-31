//! Previews of cues, beside the show and on a device of their own.

use super::*;

#[test]
fn preview_plays_without_touching_the_show() {
    let first = sound("1", "len300.wav");
    let id = first.id;
    let mut rig = Rig::new(vec![first, sound("2", "len300.wav")]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    assert!(rig.active().is_empty());
    assert!(rig.runner.is_idle());
    assert_eq!(rig.playhead().as_deref(), Some("1"));
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends by itself");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_preview_sounds_as_the_cue_in_the_show() {
    let mut song = with_speed(sound("1", "len2000.wav"), 50.0, true, 3.0);
    if let CueKind::Sound(s) = &mut song.kind {
        (s.start, s.end, s.pan, s.volume_db) = (0.5, Some(1.5), 2.0, -6.0);
    }
    let (id, other) = (song.id, wait("2", 1.0));
    let other_id = other.id;
    let rig = Rig::new(vec![song, other]);
    let sound = rig.runner.preview_sound(id).unwrap();
    assert_eq!((sound.start, sound.end, sound.pan), (0.5, Some(1.5), 1.0), "pan clamped");
    assert!(sound.path.ends_with("len2000.wav"));
    assert!((sound.gain - jq_engine::db_to_gain(-6.0)).abs() < 1e-4);
    assert_eq!(sound.rate, 0.5);
    assert!((sound.pitch - 2f32.powf(3.0 / 12.0)).abs() < 1e-4, "{}", sound.pitch);
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(48_000, vec![0.0; 96_000 * 2]));
    let voice = sound.voice(buffer, 24_000, 72_000, 2, |d| (d.as_secs_f64() * 48_000.0) as u32);
    assert_eq!(
        (voice.start, voice.end, voice.out, voice.rate),
        (24_000, Some(72_000), jq_engine::VoiceOut::Direct(2), 0.5)
    );
    assert_eq!(voice.end_blend_frames, 480);
    assert!(rig.runner.preview_sound(other_id).is_err(), "not a sound cue");
}

/// The preview's voice has the cue's fades as the show's has them, from the cue's start on (also from inside the
/// fade-in), and its end fade if it ends where the cue does.
#[test]
fn a_preview_fades_as_the_cue_where_it_starts_and_ends_with_it() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end, s.fade_in, s.fade_out, s.end_fade) = (0.5, Some(1.5), 0.2, 0.3, true);
        s.curves = FadeCurves::both(FadeCurve::S_CURVE);
    }
    let id = cue.id;
    let mut other = sound("2", "len2000.wav");
    if let CueKind::Sound(s) = &mut other.kind {
        (s.fade_out, s.end_fade) = (0.3, false);
    }
    let other_id = other.id;
    let rig = Rig::new(vec![cue, other]);
    let no_end_fade = rig.runner.preview_sound(other_id).unwrap();
    assert_eq!(no_end_fade.end_fade, 0.0, "a fade-out only for stopping it");
    let sound = rig.runner.preview_sound(id).unwrap();
    assert_eq!(
        (sound.fade_in, sound.end_fade, sound.fade_in_curve, sound.end_fade_curve),
        (0.2, 0.3, Curve::S, Curve::S)
    );
    let buffer = Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![0.0; 2000 * 2]));
    let frames = |d: Duration| (d.as_secs_f64() * f64::from(RATE)).round() as u32;
    let whole = sound.voice(buffer.clone(), 500, 1500, 0, frames);
    assert_eq!(
        (whole.fade_in_frames, whole.end_fade_frames, whole.fade_in_curve, whole.end_fade_curve),
        (200, 300, Curve::S, Curve::S)
    );
    assert_eq!(whole.fade_in_at, 500);
    let inside = sound.voice(buffer.clone(), 600, 1200, 0, frames);
    assert_eq!((inside.fade_in_frames, inside.fade_in_at), (200, 500), "the fade-in at its level there");
    assert_eq!(inside.end_fade_frames, 0, "not to the cue's end");
    let before = sound.voice(buffer.clone(), 300, 1500, 0, frames);
    assert_eq!(
        (before.fade_in_frames, before.end_fade_frames),
        (0, 300),
        "what lies before the start, as it is"
    );
    let past_end = sound.voice(buffer.clone(), 500, 2000, 0, frames);
    assert_eq!((past_end.fade_in_frames, past_end.end_fade_frames), (200, 0), "to the file's end");
    let without = PreviewSound { end: None, ..sound.clone() };
    assert_eq!(
        without.voice(buffer, 1000, 2000, 0, frames).end_fade_frames,
        300,
        "the cue ends with the file"
    );
}

#[test]
fn a_preview_starting_at_the_cue_start_fades_in() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.fade_in = 1.0;
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    let mut out = vec![0.0; 10 * 2];
    rig.mixer.process(&mut out);
    let early = out[0].abs();
    rig.run(800);
    rig.mixer.process(&mut out);
    let later = out[0].abs();
    assert!(later > 0.0 && early < later * 0.5, "fades in: {early} then {later}");
}

#[test]
fn a_vamp_preview_plays_around_the_loop_point_and_stops() {
    let mut cue = sound("1", "len5000.wav");
    let vamp = Vamp { start: 1.0, end: 2.0 };
    if let CueKind::Sound(s) = &mut cue.kind {
        s.vamps = vec![vamp];
    }
    let (id, draft) = match &cue.kind {
        CueKind::Sound(s) => (cue.id, s.clone()),
        _ => unreachable!(),
    };
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_vamp(id, draft, vamp, 0.3);
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!((1.7..1.8).contains(&at), "from before the vamp's end: {at}");
    rig.run(400);
    let at = preview_position(&rig);
    assert!((1.0..1.25).contains(&at), "jumped back to the vamp's start: {at}");
    assert!(rig.active().is_empty(), "the show stays alone");
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "stopped after the vamp's start");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn a_preview_after_a_vamp_preview_plays_on_past_the_loop_point() {
    let mut cue = sound("1", "len5000.wav");
    let vamp = Vamp { start: 1.0, end: 2.0 };
    if let CueKind::Sound(s) = &mut cue.kind {
        s.vamps = vec![vamp];
    }
    let (id, draft) = match &cue.kind {
        CueKind::Sound(s) => (cue.id, s.clone()),
        _ => unreachable!(),
    };
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_vamp(id, draft.clone(), vamp, 0.3);
    wait_preview_playing(&mut rig);
    rig.runner.preview_draft(id, draft, 3.0, None);
    wait_preview_playing(&mut rig);
    rig.run(1000);
    assert!(rig.runner.state(rig.now()).preview.is_some(), "plays on: no loop point to stop after");
    assert!(preview_position(&rig) > 3.5);
}

#[test]
fn preview_toggles_and_switches_cues() {
    let (a, b) = (sound("1", "len2000.wav"), sound("2", "len2000.wav"));
    let (ida, idb) = (a.id, b.id);
    let mut rig = Rig::new(vec![a, b]);
    preview_on_main_pair(&mut rig);
    rig.act(Action::Preview(ida));
    wait_preview_playing(&mut rig);
    rig.act(Action::Preview(idb));
    wait_preview_playing(&mut rig);
    assert_eq!(rig.runner.state(rig.now()).preview.unwrap().cue, idb);
    rig.act(Action::Preview(idb));
    assert!(rig.runner.state(rig.now()).preview.is_none());
    rig.run(20);
    assert_eq!(rig.mixer.active_voices(), 0, "voices stopped");
}

fn preview_position(rig: &Rig) -> f64 {
    rig.runner.state(rig.now()).preview.unwrap().position
}

#[test]
fn preview_at_plays_from_the_position_to_the_file_end() {
    let mut cue = sound("1", "len2000.wav");
    if let CueKind::Sound(s) = &mut cue.kind {
        (s.start, s.end) = (0.2, Some(0.5));
    }
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 1.0, None);
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!((1.0..1.1).contains(&at), "{at}");
    rig.run(500);
    let at = preview_position(&rig);
    assert!(at > 1.45, "plays past the cue's end: {at}");
    assert!(rig.active().is_empty(), "the show stays alone");
    rig.run(700);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends at the file's end");
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn preview_at_stops_at_the_given_end() {
    let cue = sound("1", "len5000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 1.0, Some(1.3));
    wait_preview_playing(&mut rig);
    rig.run(400);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ended at 1.3 s");
}

#[test]
fn preview_at_moves_a_playing_preview() {
    let cue = sound("1", "len5000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 3.0, None);
    wait_preview_playing(&mut rig);
    rig.runner.preview_at(id, 0.5, None);
    rig.run(100);
    let at = preview_position(&rig);
    assert!((0.55..0.7).contains(&at), "{at}");
    assert_eq!(rig.mixer.active_voices(), 1, "the same voice moved");
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    let at = preview_position(&rig);
    assert!(at < 0.1, "the cue's own preview from its start: {at}");
}

#[test]
fn preview_at_waits_for_the_streamed_part() {
    let cue = sound("1", "stream.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    // Second chunk, not loaded.
    rig.runner.preview_at(id, 70.0, None);
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
    }
    assert!(rig.runner.state(rig.now()).preview.is_some_and(|p| !p.playing), "waits instead of silence");
    assert_eq!(rig.mixer.active_voices(), 0);
    rig.runner.preview_at(id, 1.0, None);
    wait_preview_playing(&mut rig);
    assert!(rig.runner.take_notices().is_empty());
}

#[test]
fn preview_needs_an_output() {
    let cue = sound("1", "len300.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    rig.act(Action::Preview(id));
    assert!(rig.runner.state(rig.now()).preview.is_none());
    let notices = rig.runner.take_notices();
    assert!(matches!(&notices[..], [Notice::NoPreviewOutput | Notice::PreviewPlaceholder]), "{notices:?}");
}

/// The preview output's level is on a preview from its first sample, moves one that plays, and leaves the show alone.
#[test]
fn the_preview_level_moves_only_the_preview() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    (settings.preview_device, settings.preview_level_db) = (Some("Kopfhörer".into()), -6.0);
    rig.runner.set_settings(settings.clone());
    let (ctl, mut headphones) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    rig.runner.set_preview_engine(Some(ctl));
    rig.act(Action::Go);
    rig.run(50);
    let show = rig.render(10)[0];
    assert!(show > 0.0);
    rig.act(Action::Preview(id));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut out = vec![0.0; 2];
    while headphones.active_voices() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
        headphones.process(&mut out);
    }
    let at = |db: f32| show * jq_engine::db_to_gain(db);
    assert!((out[0] - at(-6.0)).abs() < 1e-5, "{} from the first sample", out[0]);
    for (level, heard) in [(3.0, at(3.0)), (jq_show::SILENCE_DB, 0.0)] {
        settings.preview_level_db = level;
        rig.runner.set_settings(settings.clone());
        // Past the smoothing.
        headphones.process(&mut vec![0.0; 100 * 2]);
        headphones.process(&mut out);
        assert!((out[0] - heard).abs() < 1e-5, "{} at {level}", out[0]);
    }
    // One that is tried lies over that of the settings until it is taken back, also when those are set.
    let mut heard = |rig: &mut Rig, level: Option<f64>| {
        rig.runner.hear_preview_level(level);
        rig.runner.set_settings(settings.clone());
        headphones.process(&mut vec![0.0; 100 * 2]);
        headphones.process(&mut out);
        out[0]
    };
    let tried = heard(&mut rig, Some(-12.0));
    assert!((tried - at(-12.0)).abs() < 1e-5, "{tried}");
    assert_eq!(rig.runner.settings().preview_level_db, jq_show::SILENCE_DB);
    assert_eq!(heard(&mut rig, None), 0.0);
    assert_eq!(rig.render(10)[0], show);
}

#[test]
fn preview_plays_on_a_separate_device() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    let mut settings = rig.runner.settings().clone();
    settings.preview_device = Some("Kopfhörer".into());
    rig.runner.set_settings(settings);
    let (ctl, mut headphones) = engine(EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 2) });
    rig.runner.set_preview_engine(Some(ctl));
    rig.act(Action::Preview(id));
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut out = vec![0.0; 20];
    while headphones.active_voices() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
        rig.run(10);
        headphones.process(&mut out);
    }
    assert_eq!(headphones.active_voices(), 1, "plays on the preview device");
    assert_eq!(rig.mixer.active_voices(), 0, "nothing on the main device");
    assert!(out.iter().any(|&s| s != 0.0));
}

#[test]
fn a_draft_is_previewed_in_its_own_cue_time() {
    let cue = sound("1", "len2000.wav");
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    let CueKind::Sound(mut draft) = rig.runner.show().cues[0].kind.clone() else { unreachable!() };
    draft.parts = arrangement();
    rig.runner.preview_draft(id, draft.clone(), 0.5, None);
    wait_preview_playing(&mut rig);
    rig.run(500);
    let at = preview_position(&rig);
    assert!((1.0..1.1).contains(&at), "cue time: {at}");
    rig.run(400);
    let p = rig.runner.state(rig.now()).preview;
    assert!(p.is_none(), "ends with the draft's parts: {p:?}");
    // Up to a time of the draft; the same draft moves the playing preview.
    rig.runner.preview_draft(id, draft.clone(), 0.0, Some(1.2));
    wait_preview_playing(&mut rig);
    rig.runner.preview_draft(id, draft, 0.6, Some(1.2));
    rig.run(100);
    let at = preview_position(&rig);
    assert!((0.65..0.75).contains(&at), "{at}");
    assert_eq!(rig.mixer.active_voices(), 1, "the same voice moved");
    rig.run(600);
    assert!(rig.runner.state(rig.now()).preview.is_none(), "ends at 1.2 s");
    assert!(rig.runner.take_notices().is_empty());
    let sound = rig.runner.preview_sound(id).unwrap();
    assert!(sound.arranged.is_none(), "the show's cue is unchanged");
}

/// A cue that the show does not have, or has otherwise: it is previewed as it is given, and follows its edits.
#[test]
fn a_cue_that_is_only_edited_is_previewed_as_it_is_given() {
    let mut rig = Rig::new(vec![sound("1", "len300.wav")]);
    preview_on_main_pair(&mut rig);
    let mut draft = sound("", "len2000.wav");
    let id = draft.id;
    rig.runner.preview_cue(draft.clone());
    wait_preview_playing(&mut rig);
    rig.run(500);
    assert!((0.45..0.55).contains(&preview_position(&rig)));
    assert!(rig.active().is_empty());

    // Its effects at once; the preview is the same, so asked for again it stops.
    let delay = jq_show::Delay { time: 0.1, feedback: 0.5, wet: 1.0, ..Default::default() };
    let effect = jq_show::Effect::new(jq_show::EffectKind::Delay(delay));
    *draft.kind.effects_mut().unwrap() = vec![effect].into();
    draft.title = "Edited".into();
    rig.runner.edit_previewed(&draft);
    rig.run(100);
    assert!((0.55..0.65).contains(&preview_position(&rig)), "goes on");
    rig.run(1500);
    assert!(rig.runner.state(rig.now()).preview.is_some(), "the echoes after its end");
    rig.runner.preview_cue(draft.clone());
    assert!(rig.runner.state(rig.now()).preview.is_none());

    // From a place on, and moved there while it plays.
    rig.runner.preview_cue_at(draft.clone(), 1.0, None);
    wait_preview_playing(&mut rig);
    rig.runner.preview_cue_at(draft.clone(), 0.2, None);
    rig.run(50);
    assert!((0.2..0.3).contains(&preview_position(&rig)));
    // Edits of others do not concern it; it ends with its own editor.
    rig.runner.edit_previewed(&sound("", "len300.wav"));
    assert_eq!(rig.runner.state(rig.now()).preview.unwrap().cue, id);
    rig.runner.stop_previewed_draft();
    assert!(rig.runner.state(rig.now()).preview.is_none());

    // Those of the show are not stopped with it, and no wait cue is heard.
    let shown = rig.runner.show().cues[0].id;
    rig.act(Action::Preview(shown));
    rig.runner.stop_previewed_draft();
    assert_eq!(rig.runner.state(rig.now()).preview.unwrap().cue, shown);
    rig.runner.preview_cue(wait("", 1.0));
    assert!(rig.runner.state(rig.now()).preview.is_none());
    assert!(rig.runner.take_notices().is_empty());
    assert!(rig.runner.show().cue(id).is_none());
}

/// With a stretcher the old place is heard for a while longer; the position must not go back there.
#[test]
fn a_jump_moves_the_position_of_a_preview_once() {
    let cue = with_speed(sound("1", "len9000.wav"), 50.0, true, 0.0);
    let id = cue.id;
    let mut rig = Rig::new(vec![cue]);
    preview_on_main_pair(&mut rig);
    rig.runner.preview_at(id, 1.0, None);
    wait_preview_playing(&mut rig);
    rig.run(500);
    for target in [6.0, 3.0] {
        rig.runner.preview_at(id, target, None);
        let mut last = preview_position(&rig);
        assert_eq!(last, target);
        for _ in 0..60 {
            rig.run(10);
            let at = preview_position(&rig);
            assert!((-0.002..0.05).contains(&(at - last)), "from {last} to {at}");
            last = at;
        }
        assert!(last > target + 0.1, "it goes on: {last}");
    }
}
