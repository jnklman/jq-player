use std::collections::HashSet;

use super::*;
use crate::bus::BusSend;
use crate::curve::FadeCurve;
use crate::input::LiveCue;

#[test]
fn a_playlist_item_plays_with_its_overrides() {
    let mut p = PlaylistCue { volume_db: -3.0, pan: -1.0, fade_in: 2.0, ..PlaylistCue::new(vec![]) };
    p.speed.rate = 90.0;
    let overrides = ItemOverrides {
        gain_db: -6.0,
        start: 1.5,
        end: Some(20.0),
        pan: Some(0.5),
        rate: Some(110.0),
        ..ItemOverrides::default()
    };
    p.items = vec![
        PlaylistItem::new("a.wav"),
        PlaylistItem { normalize_db: Some(2.0), overrides, ..PlaylistItem::new("b.wav") },
    ];
    let a = p.item(0).unwrap();
    assert_eq!((a.volume_db, a.normalize_db, a.pan, a.fade_in, a.speed.rate), (-3.0, None, -1.0, 2.0, 90.0));
    let b = p.item(1).unwrap();
    assert_eq!(
        (b.volume_db, b.normalize_db, b.pan, b.fade_in, b.speed.rate),
        (-9.0, Some(2.0), 0.5, 2.0, 110.0)
    );
    assert_eq!((a.start, a.end, b.start, b.end), (0.0, None, 1.5, Some(20.0)));
    assert!(b.speed.preserve_pitch, "what is not overridden stays the playlist's");
    // Only what is set is stored, next to the file.
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(
        json["items"],
        serde_json::json!([
            {"file": "a.wav"},
            {
                "file": "b.wav", "normalize_db": 2.0, "gain_db": -6.0, "start": 1.5, "end": 20.0,
                "pan": 0.5, "rate": 110.0
            }
        ])
    );
    assert_eq!(serde_json::from_value::<PlaylistCue>(json).unwrap(), p);
}

/// An item plays its parts like a sound cue; an edit of them, made on the item as a sound cue, goes back into it
/// with the start and end it moved.
#[test]
fn a_playlist_item_plays_and_takes_back_its_parts() {
    use crate::parts::Part;
    let mut p = PlaylistCue::new(vec!["a.wav".into(), "b.wav".into()]);
    p.items[1].parts = vec![Part::file(0.0, 10.0), Part::file(20.0, 30.0)];
    p.items[1].overrides.start = 12.0;
    let mut b = p.item(1).unwrap();
    assert_eq!(b.parts, p.items[1].parts);
    assert!(p.item(0).unwrap().parts.is_empty());
    // The second part goes first: the start moves with its material.
    b.move_part(1, 0, 40.0);
    p.set_item_parts(1, &b);
    assert_eq!(p.items[1].parts, [Part::file(20.0, 30.0), Part::file(0.0, 10.0)]);
    assert_eq!(p.items[1].overrides.start, 2.0);
    let json = serde_json::to_value(&p).unwrap();
    assert!(json["items"][0].get("parts").is_none(), "only where there are some");
    assert_eq!(json["items"][1]["parts"][0]["from"], 20.0);
    assert_eq!(serde_json::from_value::<PlaylistCue>(json).unwrap(), p);
}

#[test]
fn a_value_is_not_taken_for_a_step() {
    let previous = || Targets::Previous(PreviousKeyword::Previous);
    let CueKind::Volume(mut volume) = CueKind::control(ControlKind::Volume, previous()) else { panic!() };
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!((volume.volume_db, volume.duration), (Some(0.0), None));
    volume.volume_db = Some(-10.0);
    volume.set_action(VolumeAction::FadeBy);
    assert_eq!((volume.volume_db, volume.duration), (Some(0.0), Some(0.0)));
    (volume.volume_db, volume.duration) = (Some(3.0), Some(2.0));
    volume.set_action(VolumeAction::FadeBy);
    assert_eq!(volume.volume_db, Some(3.0), "the same again changes nothing");
    // A step above the maximum level is no level to be lowered.
    let mut cue = Cue::new(CueKind::Volume(VolumeCue { volume_db: Some(9.0), ..volume.clone() }));
    cue.cap_changed_levels(None, LevelLimits::default());
    assert!(cue.kind.is_step() && cue.levels().is_empty());
    assert!(matches!(&cue.kind, CueKind::Volume(v) if v.volume_db == Some(9.0)));
    volume.set_action(VolumeAction::FadeOut);
    assert_eq!((volume.volume_db, volume.duration), (None, Some(2.0)));
    assert_eq!(volume.targets, previous());

    let CueKind::Rate(mut rate) = CueKind::control(ControlKind::Rate, previous()) else { panic!() };
    rate.set_relative(true);
    assert_eq!((rate.rate, rate.transpose), (Some(0.0), None));
    rate.set_relative(false);
    assert_eq!((rate.rate, rate.transpose), (Some(100.0), None));
    let CueKind::Pan(mut pan) = CueKind::control(ControlKind::Pan, previous()) else { panic!() };
    pan.pan = 1.0;
    pan.set_relative(true);
    assert_eq!((pan.relative, pan.pan), (true, 0.0));
}

#[test]
fn converting_a_control_cue_keeps_targets_duration_and_curve() {
    let id = CueId::new();
    let volume = CueKind::Volume(VolumeCue {
        targets: Targets::Cues(vec![id]),
        action: VolumeAction::FadeTo,
        volume_db: Some(-6.0),
        duration: Some(4.0),
        curve: FadeCurve::LINEAR,
        sends: vec![BusSend::new("foyer")],
        keep_level: true,
    });
    // Its sends are its own.
    let back = volume.convert(ControlKind::Pan).unwrap().convert(ControlKind::Volume).unwrap();
    for converted in [back, volume.convert(ControlKind::Volume).unwrap()] {
        let CueKind::Volume(v) = converted else { panic!() };
        assert_eq!((v.sends, v.keep_level, v.duration), (vec![], false, Some(4.0)));
    }
    let Some(CueKind::Pan(p)) = volume.convert(ControlKind::Pan) else { panic!() };
    assert_eq!((p.targets, p.duration, p.curve), (Targets::Cues(vec![id]), 4.0, FadeCurve::LINEAR));
    let Some(CueKind::Reset(r)) = CueKind::Pan(PanCue {
        targets: Targets::All(AllKeyword::All),
        pan: 1.0,
        relative: false,
        duration: 2.0,
        curve: FadeCurve::S_CURVE,
    })
    .convert(ControlKind::Reset) else {
        panic!()
    };
    assert_eq!((r.targets, r.duration), (Targets::All(AllKeyword::All), 2.0));
    let all = CueKind::control(ControlKind::Pause, Targets::Bus { bus: "main".into() });
    let Some(CueKind::StartStop(s)) = all.convert(ControlKind::StartStop) else { panic!() };
    assert_eq!(s.targets, Targets::Previous(PreviousKeyword::Previous), "a start needs cues");
    assert_eq!(CueKind::Wait(WaitCue { duration: 1.0 }).convert(ControlKind::Pan), None);
}

fn bus_fade(bus: &str, action: VolumeAction, volume_db: Option<f64>) -> VolumeCue {
    let targets = Targets::BusFader { bus_fader: bus.into() };
    VolumeCue {
        targets,
        action,
        volume_db,
        duration: Some(3.0),
        curve: FadeCurve::default(),
        sends: Vec::new(),
        keep_level: false,
    }
}

/// Fades only the send to the foyer.
fn send_fade(action: VolumeAction, level_db: f64) -> VolumeCue {
    let sends = vec![BusSend { bus: "foyer".into(), level_db }];
    let targets = Targets::All(AllKeyword::All);
    VolumeCue { targets, sends, keep_level: true, ..bus_fade("", action, None) }
}

#[test]
fn a_fade_to_a_level_starts_at_0_db_unless_it_has_one() {
    let mut volume = VolumeCue { volume_db: None, ..send_fade(VolumeAction::FadeOut, 0.0) };
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!(volume.volume_db, Some(0.0));
    volume.volume_db = Some(-12.0);
    volume.set_action(VolumeAction::FadeOut);
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!(volume.volume_db, Some(-12.0), "it keeps the one it had");
    volume.volume_db = None;
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!(volume.volume_db, None, "the same again leaves silence alone");
}

#[test]
fn the_sends_a_volume_cue_fades_start_again_with_its_level() {
    let mut volume = send_fade(VolumeAction::FadeTo, -6.0);
    let foyer = |level_db| [BusSend { bus: "foyer".into(), level_db }];
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(-6.0)[..], false));
    volume.set_action(VolumeAction::FadeBy);
    assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(0.0)[..], false));
    volume.sends[0].level_db = 3.0;
    volume.set_action(VolumeAction::FadeBy);
    assert_eq!(volume.faded_sends(), foyer(3.0), "the same again changes nothing");
    volume.set_action(VolumeAction::FadeTo);
    assert_eq!((volume.faded_sends(), volume.fades_level()), (&foyer(0.0)[..], false));
    volume.set_action(VolumeAction::FadeOut);
    assert_eq!((&volume.sends[..], volume.keep_level, volume.fades_level()), (&[][..], false, true));
}

#[test]
fn a_cue_that_fades_out_or_a_bus_has_no_sends() {
    let out = send_fade(VolumeAction::FadeOut, -6.0);
    let fader = Targets::BusFader { bus_fader: "main".into() };
    let fader = VolumeCue { targets: fader, ..send_fade(VolumeAction::FadeTo, -6.0) };
    assert!(out.faded_sends().is_empty() && out.fades_level());
    assert!(fader.faded_sends().is_empty() && !fader.fades_level());

    // What a file edited by hand has left over goes, in a group too.
    let kept = send_fade(VolumeAction::FadeBy, -6.0);
    let cue = |volume: &VolumeCue| Cue::new(CueKind::Volume(volume.clone()));
    let inner = vec![cue(&out), cue(&fader), cue(&kept)];
    let group = Cue::new(CueKind::Group(GroupCue { cues: inner, ..GroupCue::default() }));
    let mut show = Show { cues: vec![cue(&fader), group], ..Show::default() };
    show.settle_targets();
    let volumes = show.all().into_iter().filter_map(|cue| match &cue.kind {
        CueKind::Volume(volume) => Some(volume.clone()),
        _ => None,
    });
    let none = |volume: VolumeCue| VolumeCue { sends: vec![], keep_level: false, ..volume };
    let expected = [none(fader.clone()), none(out), none(fader), kept];
    assert_eq!(volumes.collect::<Vec<_>>(), expected);
}

#[test]
fn a_level_that_is_not_faded_is_none() {
    let mut volume = send_fade(VolumeAction::FadeTo, 0.0);
    volume.volume_db = Some(20.0);
    let mut cue = Cue::new(CueKind::Volume(volume));
    let before = cue.clone();
    cue.cap_changed_levels(None, LevelLimits::default());
    assert!(cue == before && cue.levels().is_empty());
    // Once it is, it has to be in the limits.
    let CueKind::Volume(volume) = &mut cue.kind else { unreachable!() };
    volume.keep_level = false;
    cue.cap_changed_levels(Some(&before), LevelLimits::default());
    assert_eq!(cue.levels(), [(cue.id, 6.0)]);
}

#[test]
fn a_bus_fader_gives_way_to_the_cues_on_the_bus_where_it_cannot_be_moved() {
    let on_bus = Some(Targets::Bus { bus: "foyer".into() });
    let mut volume = bus_fade("foyer", VolumeAction::FadeTo, Some(-6.0));
    assert_eq!(volume.fades_bus(), Some("foyer"));
    volume.set_action(VolumeAction::FadeBy);
    assert_eq!((volume.fades_bus(), volume.targets.bus()), (Some("foyer"), Some("foyer")));
    for kind in [
        ControlKind::Pause,
        ControlKind::Volume,
        ControlKind::Pan,
        ControlKind::Rate,
        ControlKind::Position,
        ControlKind::ExitLoop,
        ControlKind::Reset,
    ] {
        // (A volume cue made anew fades out.)
        let converted = CueKind::Volume(volume.clone()).convert(kind).unwrap();
        assert_eq!(converted.targets(), on_bus.as_ref(), "{kind:?}");
    }
    let start = CueKind::Volume(volume.clone()).convert(ControlKind::StartStop).unwrap();
    assert_eq!(start.targets(), Some(&Targets::Previous(PreviousKeyword::Previous)));
    volume.set_action(VolumeAction::FadeOut);
    assert_eq!((volume.fades_bus(), Some(&volume.targets)), (None, on_bus.as_ref()));

    // As only a file edited by hand has it, or a preset: in the list, a group and on a button.
    let targets = Targets::BusFader { bus_fader: "foyer".into() };
    let reset = || Cue::new(CueKind::control(ControlKind::Reset, targets.clone()));
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![reset()], ..GroupCue::default() }));
    let fade = Cue::new(CueKind::Volume(bus_fade("foyer", VolumeAction::FadeTo, None)));
    let mut page = crate::board::BoardPage::new("Page".into());
    page.buttons.push(crate::board::BoardButton::own(crate::board::Cell::new(0, 0), reset()));
    let mut show =
        Show { cues: vec![reset(), group, fade.clone()], soundboard: vec![page], ..Show::default() };
    show.settle_targets();
    let settled: Vec<Option<Targets>> = show.all().iter().map(|cue| cue.kind.targets().cloned()).collect();
    assert_eq!(settled, [on_bus.clone(), None, on_bus.clone(), Some(targets), on_bus]);
    assert_eq!(show.chosen_targets(fade.id, fade.kind.targets().unwrap()), []);
}

#[test]
fn a_level_a_bus_is_faded_to_has_the_limits_of_busses() {
    let limits = LevelLimits { max_db: -10.0, min_db: -40.0 };
    let level = |cue: &Cue| cue.levels()[0].1;
    let mut fade = Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeTo, Some(5.0))));
    fade.cap_changed_levels(None, limits);
    assert_eq!(level(&fade), 0.0);
    // The same number for cues is another level.
    let before = fade.clone();
    *fade.kind.targets_mut().unwrap() = Targets::Bus { bus: "main".into() };
    fade.cap_changed_levels(Some(&before), limits);
    assert_eq!(level(&fade), -10.0);

    let fade = |db| Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeTo, Some(db))));
    let step = Cue::new(CueKind::Volume(bus_fade("main", VolumeAction::FadeBy, Some(20.0))));
    let mut show = Show { cues: vec![fade(4.0), fade(-50.0), fade(-1.0), step], ..Show::default() };
    let changes = show.clamp_levels(LevelLimits::default(), limits);
    let levels: Vec<f64> = show.cues[..3].iter().map(level).collect();
    assert_eq!(levels, [0.0, SILENCE_DB, -1.0]);
    assert_eq!(changes.capped_bus_fades, [show.cues[0].id]);
    assert_eq!((changes.capped, changes.silenced), (vec![], vec![show.cues[1].id]));
    assert!(matches!(&show.cues[3].kind, CueKind::Volume(v) if v.volume_db == Some(20.0)));
}

#[test]
fn previous_control_target_skips_cues_that_cannot_receive_changes() {
    let mut group = Cue::new(CueKind::Group(GroupCue::default()));
    let sound = Cue::new(CueKind::Sound(SoundCue::new("sound.wav")));
    if let CueKind::Group(g) = &mut group.kind {
        g.cues.push(Cue::new(CueKind::Group(GroupCue { mode: GroupMode::All, cues: vec![sound] })));
    }
    let empty_group = Cue::new(CueKind::Group(GroupCue::default()));
    let pause = Cue::new(CueKind::Pause(PauseCue {
        targets: Targets::Previous(PreviousKeyword::Previous),
        action: PauseAction::Pause,
    }));
    let target = Cue::new(CueKind::Pause(PauseCue {
        targets: Targets::Previous(PreviousKeyword::Previous),
        action: PauseAction::Pause,
    }));
    let show = Show { cues: vec![group.clone(), empty_group, pause, target.clone()], ..Show::default() };
    assert_eq!(show.previous_control_target_before(target.id), Some(group.id));

    let playlist = Cue::new(CueKind::Playlist(PlaylistCue::new(vec![])));
    let show = Show { cues: vec![group, playlist.clone(), target.clone()], ..Show::default() };
    assert_eq!(show.previous_control_target_before(target.id), Some(playlist.id));
}

#[test]
fn new_pan_cues_use_the_s_curve() {
    let Some(CueKind::Pan(p)) = Some(CueKind::control(ControlKind::Pan, Targets::All(AllKeyword::All)))
    else {
        panic!()
    };
    assert_eq!(p.curve, FadeCurve::S_CURVE);
}

#[test]
fn speed_defaults_stay_out_of_the_file() {
    let sound = SoundCue::new("a.wav");
    let json = serde_json::to_value(&sound).unwrap();
    for key in ["rate", "preserve_pitch", "transpose", "speed"] {
        assert!(json.get(key).is_none(), "{key} in {json}");
    }
    let read: SoundCue = serde_json::from_value(serde_json::json!({ "file": "a.wav" })).unwrap();
    assert_eq!(read.speed, Speed::default());
    assert!(read.speed.preserve_pitch);
    let set = SoundCue { speed: Speed { rate: 80.0, preserve_pitch: false, transpose: -3.0 }, ..sound };
    let json = serde_json::to_value(&set).unwrap();
    assert_eq!(json["rate"], 80.0);
    assert_eq!(json["preserve_pitch"], false);
    assert_eq!(json["transpose"], -3.0);
    assert_eq!(serde_json::from_value::<SoundCue>(json).unwrap(), set);
}

#[test]
fn speed_factors_for_the_engine() {
    let close = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 1e-9 && (b - d).abs() < 1e-9;
    let speed = |rate, preserve_pitch, transpose| Speed { rate, preserve_pitch, transpose };
    assert!(close(speed(80.0, false, 0.0).factors(), (0.8, 0.8)));
    assert!(close(speed(80.0, true, 0.0).factors(), (0.8, 1.0)));
    assert!(close(speed(100.0, true, 3.0).factors(), (1.0, 2f64.powf(0.25))));
    assert!(close(speed(50.0, false, 12.0).factors(), (0.5, 1.0)));
    // Out of range: clamped.
    assert!(close(speed(300.0, true, -20.0).factors(), (1.5, 0.5)));
    assert!(close(speed(f64::NAN, true, f64::NAN).factors(), (1.0, 1.0)));
}

#[test]
fn rate_cue_converts_with_targets_duration_and_curve() {
    let pan = CueKind::Pan(PanCue {
        targets: Targets::All(AllKeyword::All),
        pan: 0.5,
        relative: false,
        duration: 3.0,
        curve: FadeCurve::LINEAR,
    });
    let Some(CueKind::Rate(r)) = pan.convert(ControlKind::Rate) else { panic!() };
    assert_eq!(r.targets, Targets::All(AllKeyword::All));
    assert_eq!((r.duration, r.rate, r.transpose), (3.0, Some(100.0), None));
    assert_eq!(r.curve, FadeCurve::LINEAR);
    let Some(CueKind::Volume(v)) = CueKind::Rate(r).convert(ControlKind::Volume) else { panic!() };
    assert_eq!((v.duration, v.curve), (Some(3.0), FadeCurve::LINEAR));
    assert_eq!(CueKind::Wait(WaitCue { duration: 1.0 }).convert(ControlKind::Pan), None, "not a control cue");
}

fn sound(volume_db: f64) -> Cue {
    Cue::new(CueKind::Sound(SoundCue { volume_db, ..SoundCue::new("a.wav") }))
}

fn wait() -> Cue {
    Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }))
}

fn scene() -> Cue {
    Cue::new(CueKind::Scene(SceneCue {}))
}

fn group(mode: GroupMode, cues: Vec<Cue>) -> Cue {
    Cue::new(CueKind::Group(GroupCue { mode, cues }))
}

#[test]
fn cues_in_a_group_go_with_it() {
    let inner = wait();
    let deep = group(GroupMode::All, vec![inner.clone()]);
    let outer = group(GroupMode::All, vec![deep.clone()]);
    let other = wait();
    let show = Show { cues: vec![outer.clone(), other.clone()], ..Show::default() };
    assert_eq!(show.root_of(inner.id), outer.id);
    assert_eq!(show.root_of(other.id), other.id);
    assert_eq!(show.outermost(vec![other.id, inner.id, deep.id]), [other.id, deep.id]);
    let all: Vec<CueId> = with_inner(&show.cues).iter().map(|cue| cue.id).collect();
    assert_eq!(all, [outer.id, deep.id, inner.id, other.id]);
}

#[test]
fn a_cue_has_its_place_in_the_list_that_holds_it() {
    let (first, inner, own) = (wait(), wait(), wait());
    let outer = group(GroupMode::All, vec![wait(), inner.clone()]);
    let on_a_button = group(GroupMode::All, vec![own.clone()]);
    let mut page = crate::BoardPage::new("Page".into());
    page.buttons.push(crate::BoardButton::own(crate::Cell::new(0, 0), on_a_button.clone()));
    let cues = vec![first.clone(), outer.clone()];
    let show = Show { cues, soundboard: vec![page], ..Show::default() };
    assert_eq!(show.place_of(outer.id), Some((None, 1)));
    assert_eq!(show.place_of(inner.id), Some((Some(outer.id), 1)));
    assert_eq!(show.place_of(own.id), Some((Some(on_a_button.id), 0)));
    assert_eq!(show.place_of(on_a_button.id), None, "a button's own cue is in no list");
    assert_eq!(show.list_of(None).map(<[Cue]>::len), Some(2));
    assert_eq!(show.list_of(Some(outer.id)).map(<[Cue]>::len), Some(2));
    assert_eq!(show.list_of(Some(first.id)), None, "no group");
    assert!(show.can_group(&[own.id]), "inside a button's group as in the list");
    assert!(!show.can_group(&[on_a_button.id]) && !show.can_group(&[first.id, inner.id]));
}

#[test]
fn arming_several_makes_them_alike() {
    let (armed, marker) = (wait(), Cue::new(CueKind::Scene(SceneCue {})));
    let disarmed = armed.with_disarmed(true).unwrap();
    assert_eq!(all_armed([&armed, &marker]), Some(true));
    assert_eq!(all_armed([&armed, &disarmed]), Some(false));
    assert_eq!(all_armed([&marker]), None, "a scene marker is never disarmed");
    assert!(marker.with_disarmed(true).is_none() && disarmed.with_disarmed(true).is_none());
}

#[test]
fn a_point_the_type_does_not_have_is_read_as_the_nearest() {
    let at = |mut cue: Cue, at: FollowWhen| {
        cue.follow.when = at;
        cue.effective_follow()
    };
    let fading = |fade_out: f64| {
        let sound = SoundCue { fade_out, end_fade: true, ..SoundCue::new("a.wav") };
        Cue::new(CueKind::Sound(sound))
    };
    assert_eq!(at(fading(2.0), FollowWhen::BeforeFadeOut), FollowWhen::BeforeFadeOut);
    assert_eq!(at(fading(0.0), FollowWhen::BeforeFadeOut), FollowWhen::End);
    assert_eq!(at(wait(), FollowWhen::AfterFadeIn), FollowWhen::Start);
    assert_eq!(at(wait(), FollowWhen::LoopExit { of: None }), FollowWhen::End);
    let pause = Cue::new(CueKind::control(ControlKind::Pause, Targets::Cues(Vec::new())));
    assert_eq!(at(pause.clone(), FollowWhen::End), FollowWhen::Start);
    assert_eq!(at(pause, FollowWhen::AfterEnd { secs: 2.0 }), FollowWhen::After { secs: 2.0 });
}

#[test]
fn a_live_cue_has_points_before_its_end_only_with_a_duration() {
    let live = |duration, fade_in| {
        let live = LiveCue { duration, fade_in, end_fade: true, fade_out: 2.0, ..LiveCue::new("mic") };
        Cue::new(CueKind::Live(live))
    };
    let at = |mut cue: Cue, at: FollowWhen| {
        cue.follow.when = at;
        cue.effective_follow()
    };
    let before_end = FollowWhen::BeforeEnd { secs: 3.0 };
    for when in [FollowWhen::BeforeFadeOut, before_end] {
        assert_eq!(at(live(Some(10.0), 0.0), when), when);
        assert_eq!(at(live(None, 0.0), when), FollowWhen::End);
    }
    assert_eq!(at(live(None, 1.0), FollowWhen::AfterFadeIn), FollowWhen::AfterFadeIn);
    assert_eq!(at(live(None, 0.0), FollowWhen::AfterFadeIn), FollowWhen::Start);
    let after = FollowWhen::AfterEnd { secs: 1.0 };
    assert_eq!(at(live(None, 0.0), after), after);
}

#[test]
fn a_live_cue_has_neither_rate_nor_position_nor_loops() {
    let live = Cue::new(CueKind::Live(LiveCue::new("mic")));
    use ControlKind::*;
    for kind in [StartStop, Pause, Volume, Pan, Reset] {
        assert!(kind.can_act_on(&live), "{kind:?}");
    }
    for kind in [Rate, Position, ExitLoop] {
        assert!(!kind.can_act_on(&live), "{kind:?}");
    }
    assert!(live.is_sounding() && live.makes_sound() && live.accepts_control_changes());
    assert!(live.media_files().is_empty());
}

fn volume_of(show: &Show, id: CueId) -> f64 {
    match &show.cue(id).unwrap().kind {
        CueKind::Sound(s) => s.volume_db,
        _ => panic!("not a sound cue"),
    }
}

#[test]
fn played_level_respects_the_limits() {
    let limits = LevelLimits::default();
    assert_eq!((limits.max_db, limits.min_db), (6.0, -60.0));
    assert_eq!(limits.level(-10.0, -3.0), Some(-13.0));
    assert_eq!(limits.level(0.0, 10.0), Some(6.0), "capped at the maximum");
    assert_eq!(limits.level(-60.0, 30.0), None, "at the minimum is silence, whatever the offset");
    assert_eq!(limits.level(f64::NAN, 0.0), None);
    assert_eq!(limits.level(-6.0, f64::NAN), Some(-6.0), "a broken offset counts as none");
    assert_eq!(limits.level(-6.0, f64::INFINITY), Some(-6.0));

    assert!(limits.caps(0.0, 10.0));
    assert!(!limits.caps(0.0, 6.0), "exactly the maximum is not capped");
    assert!(!limits.caps(-70.0, 100.0), "silence is not capped");

    assert!(limits.silences(-60.0));
    assert!(!limits.silences(-59.9));
    assert!(!limits.silences(SILENCE_DB), "set to silence on purpose");
}

#[test]
fn new_limits_cap_and_silence_volumes_inside_groups_too() {
    let (loud, quiet_before, silent, quiet_now) =
        (sound(10.0), sound(-65.0), sound(SILENCE_DB), sound(-50.0));
    let inner = sound(8.0);
    let ids = [loud.id, quiet_before.id, silent.id, quiet_now.id, inner.id];
    let mut fade =
        Cue::new(CueKind::control(ControlKind::Volume, Targets::Previous(PreviousKeyword::Previous)));
    if let CueKind::Volume(v) = &mut fade.kind {
        v.volume_db = Some(9.0);
    }
    let fade_id = fade.id;
    let mut show = Show {
        cues: vec![loud, quiet_before, silent, quiet_now, group(GroupMode::All, vec![inner]), fade],
        ..Show::default()
    };
    let new = LevelLimits { max_db: 3.0, min_db: -40.0 };
    let changes = show.clamp_levels(LevelLimits::default(), new);
    assert_eq!(changes.capped, [ids[0], ids[4], fade_id]);
    assert_eq!(changes.silenced, [ids[3]], "only what was audible before is reported");
    let volumes: Vec<f64> = ids.iter().map(|id| volume_of(&show, *id)).collect();
    assert_eq!(volumes, [3.0, SILENCE_DB, SILENCE_DB, SILENCE_DB, 3.0]);

    // Lowering the minimum again brings nothing back.
    let changes = show.clamp_levels(new, LevelLimits::default());
    assert_eq!(changes, LevelChanges::default());
    assert_eq!(volume_of(&show, ids[1]), SILENCE_DB);
}

#[test]
fn new_limits_change_the_busses_too() {
    let bus = |name: &str, level_db| Bus { level_db, ..Bus::new(name, name) };
    let mut show = Show {
        busses: vec![bus("main", 5.0), bus("quiet", -50.0), bus("before", -65.0), bus("off", SILENCE_DB)],
        ..Show::default()
    };
    let levels = |show: &Show| show.busses.iter().map(|bus| bus.level_db).collect::<Vec<_>>();
    let new = LevelLimits { max_db: 3.0, min_db: -40.0 };
    let changes = show.clamp_levels(LevelLimits::default(), new);
    assert_eq!(levels(&show), [3.0, SILENCE_DB, SILENCE_DB, SILENCE_DB]);
    assert_eq!(
        (&changes.capped_busses[..], &changes.silenced_busses[..]),
        (&["main".into()][..], &["quiet".into()][..])
    );
    assert!(changes.capped.is_empty() && changes.silenced.is_empty());

    // At 0 dB a bus changes nothing: there it stays, however low the cues are kept.
    show.busses = vec![bus("main", 0.0), bus("loud", 2.0)];
    let changes = show.clamp_levels(new, LevelLimits { max_db: -10.0, min_db: -40.0 });
    assert_eq!((levels(&show), changes.capped_busses), (vec![0.0, 0.0], vec!["loud".to_owned()]));
    let changes = show.clamp_levels(new, LevelLimits { max_db: 20.0, min_db: 3.0 });
    assert_eq!((levels(&show), changes), (vec![0.0, 0.0], LevelChanges::default()));
}

#[test]
fn only_changed_volumes_are_capped() {
    let before = sound(10.0);
    let mut cue = before.clone();
    cue.cap_changed_levels(Some(&before), LevelLimits::default());
    assert_eq!(cue.levels(), [(cue.id, 10.0)], "read from the file, untouched");
    if let CueKind::Sound(s) = &mut cue.kind {
        s.volume_db = 12.0;
    }
    cue.cap_changed_levels(Some(&before), LevelLimits::default());
    assert_eq!(cue.levels(), [(cue.id, 6.0)]);
    let mut new = sound(10.0);
    new.cap_changed_levels(None, LevelLimits::default());
    assert_eq!(new.levels(), [(new.id, 6.0)], "a new cue is capped");
    let silence_fade =
        Cue::new(CueKind::control(ControlKind::Volume, Targets::Previous(PreviousKeyword::Previous)));
    assert!(silence_fade.levels().is_empty(), "a fade without a target level sets none");
}

#[test]
fn walking_the_list_passes_scene_markers_and_respects_groups() {
    let (first, a, marker, b) = (scene(), wait(), scene(), wait());
    let (c, d) = (wait(), wait());
    let (e, f) = (wait(), wait());
    let sequence = group(GroupMode::Sequence, vec![c.clone(), d.clone()]);
    let together = group(GroupMode::All, vec![e.clone(), f.clone()]);
    let show = Show {
        cues: vec![first.clone(), a.clone(), marker.clone(), b.clone(), sequence.clone(), together.clone()],
        ..Show::default()
    };

    assert_eq!(show.playable_from(0), Some(1));
    assert_eq!(show.playable_from(2), Some(3));
    assert_eq!(show.playable_from(6), None);

    assert_eq!(show.next_after(a.id), Some(b.id), "past the scene marker");
    assert_eq!(show.next_after(c.id), Some(d.id), "a sequence chains");
    assert_eq!(show.next_after(d.id), None, "the end of the group");
    assert_eq!(show.next_after(e.id), None, "cues starting together do not chain");
    assert_eq!(show.next_after(together.id), None);
    assert_eq!(show.next_after(CueId::new()), None);

    assert_eq!(show.parent(d.id).map(|g| g.id), Some(sequence.id));
    assert_eq!(show.parent(a.id), None);
    assert_eq!(show.index_of(b.id), Some(3));
    assert_eq!(show.index_of(c.id), None, "top level only");
    let all: Vec<CueId> = show.all().iter().map(|c| c.id).collect();
    assert_eq!(all[4..], [sequence.id, c.id, d.id, together.id, e.id, f.id], "each group before its cues");
    assert_eq!(together.descendants(), [e.id, f.id]);
}

#[test]
fn a_renewed_copy_keeps_its_inner_references() {
    let inner = sound(0.0);
    let outside = CueId::new();
    let mut exit = Cue::new(CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![inner.id, outside])));
    exit.follow = Follow::new(FollowWhen::LoopExit { of: Some(inner.id) });
    let goto = Cue::new(CueKind::GoTo(GoToCue { target: Some(inner.id), start: false }));
    let mut copy = group(GroupMode::Sequence, vec![inner.clone(), exit.clone(), goto.clone()]);
    copy.link = Some(LinkId::new());
    let original = copy.clone();
    copy.renew_ids();

    assert_ne!(copy.id, original.id);
    assert_eq!(copy.link, None, "a copy is not an instance");
    let CueKind::Group(g) = &copy.kind else { panic!() };
    let new_inner = g.cues[0].id;
    assert!(![inner.id, exit.id, goto.id].contains(&new_inner));
    assert_eq!(g.cues[1].kind.targets(), Some(&Targets::Cues(vec![new_inner, outside])), "outside stays");
    assert_eq!(g.cues[1].follow.when, FollowWhen::LoopExit { of: Some(new_inner) });
    assert!(matches!(g.cues[2].kind, CueKind::GoTo(GoToCue { target: Some(t), .. }) if t == new_inner));
}

#[test]
fn a_cue_takes_the_place_of_another_with_what_is_inside() {
    let preset = || {
        let inner = sound(0.0);
        let fade = Cue::new(CueKind::control(ControlKind::Volume, Targets::Cues(vec![inner.id])));
        let mut all = group(GroupMode::Sequence, vec![inner, fade]);
        let exit = CueKind::control(ControlKind::ExitLoop, Targets::Cues(vec![all.id]));
        let CueKind::Group(g) = &mut all.kind else { panic!() };
        g.cues.push(Cue::new(exit));
        all
    };
    let (mut old, mut new) = (preset(), preset());
    let CueKind::Group(g) = &mut old.kind else { panic!() };
    g.cues[0].number = "7.1".into();
    g.cues[0].link = Some(LinkId::new());
    new.take_place_of(&old);
    assert_eq!(new, old, "ids, numbers, links and references");

    // Cues without a counterpart keep their ids.
    let CueKind::Group(g) = &mut old.kind else { panic!() };
    g.cues.truncate(1);
    let mut new = preset();
    let before = new.descendants();
    new.take_place_of(&old);
    assert_eq!(new.descendants(), [old.descendants()[0], before[1], before[2]]);
}

#[test]
fn cues_with_the_same_id_are_told_apart() {
    let inner = sound(0.0);
    let fade = Cue::new(CueKind::control(ControlKind::Volume, Targets::Cues(vec![inner.id])));
    let first = group(GroupMode::All, vec![inner, fade]);
    let single = sound(-3.0);
    let mut show =
        Show { cues: vec![first.clone(), single.clone(), first.clone(), single], ..Show::default() };
    let untouched = show.cues[..2].to_vec();
    show.separate_ids(None);
    assert_eq!(show.cues[..2], untouched);
    let ids: HashSet<CueId> = show.all().iter().map(|c| c.id).collect();
    assert_eq!(ids.len(), 8);
    let CueKind::Group(copy) = &show.cues[2].kind else { panic!() };
    assert_eq!(copy.cues[1].kind.targets(), Some(&Targets::Cues(vec![copy.cues[0].id])), "its own sound");
    let separate = show.clone();
    show.separate_ids(None);
    assert_eq!(show, separate, "nothing left to do");
}

#[test]
fn an_osc_float_too_big_to_send_can_still_be_saved() {
    let arg: OscArg = serde_json::from_str(r#"{"float": 1e300}"#).unwrap();
    assert_eq!(arg, OscArg::Float(f32::MAX));
    let json = serde_json::to_string(&arg).unwrap();
    assert_eq!(serde_json::from_str::<OscArg>(&json).unwrap(), arg, "{json}");
}

#[test]
fn endless_cues_do_not_end_by_themselves() {
    let with = |f: fn(&mut SoundCue)| {
        let mut s = SoundCue::new("a.wav");
        f(&mut s);
        Cue::new(CueKind::Sound(s))
    };
    assert!(with(|_| {}).ends_by_itself());
    assert!(with(|s| s.loop_mode = Repeat::Times(3)).ends_by_itself());
    assert!(!with(|s| s.loop_mode = Repeat::Forever).ends_by_itself());
    assert!(!with(|s| s.vamps = vec![Vamp { start: 1.0, end: 2.0 }]).ends_by_itself());
    let list = |looping| Cue::new(CueKind::Playlist(PlaylistCue { looping, ..PlaylistCue::new(vec![]) }));
    assert!(list(false).ends_by_itself());
    assert!(!list(true).ends_by_itself());
    let live = |duration| Cue::new(CueKind::Live(LiveCue { duration, ..LiveCue::new("mic") }));
    assert!(live(Some(5.0)).ends_by_itself());
    assert!(!live(None).ends_by_itself());
    assert!(!group(GroupMode::All, vec![wait(), live(None)]).ends_by_itself());
    assert!(wait().ends_by_itself());
    assert!(group(GroupMode::All, vec![wait(), list(false)]).ends_by_itself());
    assert!(!group(GroupMode::All, vec![wait(), list(true)]).ends_by_itself());
}

#[test]
fn linked_cues_follow_the_changed_one() {
    let link = Some(LinkId::new());
    let linked = |volume| Cue { link, title: format!("{volume}"), ..sound(volume) };
    let (a, b, c) = (linked(-3.0), linked(-3.0), linked(-3.0));
    let ids = [a.id, b.id, c.id];
    let before = Show { cues: vec![a, b, c], ..Show::default() };
    assert_eq!(before.linked(ids[1]), [ids[0], ids[2]]);
    assert!(before.linked(CueId::new()).is_empty());

    let mut show = before.clone();
    if let Some(Cue { kind: CueKind::Sound(s), pre_wait, .. }) = show.cue_mut(ids[1]) {
        s.volume_db = -9.0;
        *pre_wait = 2.0;
    }
    assert_eq!(show.sync_links(Some(&before)), [ids[0], ids[2]]);
    for id in ids {
        assert_eq!((volume_of(&show, id), show.cue(id).unwrap().pre_wait), (-9.0, 2.0));
    }
    assert_eq!(show.cue(ids[0]).unwrap().title, "-3", "the title belongs to the instance");
    assert!(show.sync_links(Some(&show.clone())).is_empty(), "consistent already");

    // spread_link copies from a given cue.
    if let Some(Cue { kind: CueKind::Sound(s), .. }) = show.cue_mut(ids[2]) {
        s.volume_db = 0.0;
    }
    show.spread_link(ids[2]);
    assert!(ids.iter().all(|id| volume_of(&show, *id) == 0.0));
}

#[test]
fn links_that_cannot_hold_are_dropped() {
    let link = Some(LinkId::new());
    let a = Cue { link, ..sound(-3.0) };
    let b = Cue { link, ..sound(-6.0) };
    let other_type = Cue { link, ..wait() };
    let grouped = Cue { link, ..group(GroupMode::All, vec![]) };
    let alone = Cue { link: Some(LinkId::new()), ..sound(0.0) };
    let ids = [a.id, b.id, other_type.id, grouped.id, alone.id];
    let mut show = Show { cues: vec![a, b, other_type, grouped, alone], ..Show::default() };

    // After loading: the first cue is the source.
    assert_eq!(show.sync_links(None), [ids[1]]);
    assert_eq!(volume_of(&show, ids[1]), -3.0);
    let links: Vec<bool> = ids.iter().map(|id| show.cue(*id).unwrap().link.is_some()).collect();
    assert_eq!(links, [true, true, false, false, false]);
    assert!(show.sync_links(None).is_empty());
}

#[test]
fn a_chord_is_the_same_key_whatever_its_label() {
    assert!(Chord::new("KeyY", "z").same(&Chord::new("KeyY", "y")), "the label does not make another key");
    assert_ne!(Chord::new("KeyY", "z"), Chord::new("KeyY", "y"), "but a different value");
    assert!(!Chord::new("KeyY", "z").same(&Chord::new("KeyY", "z").shift()));
}

#[test]
fn type_names_match_the_file() {
    let mut kinds = vec![
        CueKind::Sound(SoundCue::new("a.wav")),
        CueKind::Live(LiveCue::new("mic")),
        CueKind::Wait(WaitCue { duration: 1.0 }),
        CueKind::Osc(OscCue { device: None, messages: vec![] }),
        CueKind::Midi(MidiCue { messages: vec![] }),
        CueKind::Playlist(PlaylistCue::new(vec![])),
        CueKind::Group(GroupCue::default()),
        CueKind::GoTo(GoToCue::default()),
        CueKind::Scene(SceneCue {}),
    ];
    let controls = [
        ControlKind::StartStop,
        ControlKind::Pause,
        ControlKind::Volume,
        ControlKind::Pan,
        ControlKind::Rate,
        ControlKind::Position,
        ControlKind::ExitLoop,
        ControlKind::Reset,
        ControlKind::Stopwatch,
    ];
    for kind in controls {
        let cue = CueKind::control(kind, Targets::Previous(PreviousKeyword::Previous));
        assert_eq!(cue.control_kind(), Some(kind));
        assert!(cue.targets().is_some() || kind == ControlKind::Stopwatch, "{kind:?} has targets");
        kinds.push(cue);
    }
    for mut kind in kinds {
        let json = serde_json::to_value(Cue::new(kind.clone())).unwrap();
        assert_eq!(json["type"], kind.type_name());
        assert_eq!(kind.targets().is_some(), kind.targets_mut().is_some(), "{}", kind.type_name());
    }
    assert_eq!(CueKind::Scene(SceneCue {}).control_kind(), None);
}

#[test]
fn repeat_counts_below_two_are_off() {
    let parse = |json: &str| serde_json::from_str::<Repeat>(json).map_err(|e| e.to_string());
    assert_eq!(parse("0"), Ok(Repeat::Off));
    assert_eq!(parse("1"), Ok(Repeat::Off));
    assert_eq!(parse("3"), Ok(Repeat::Times(3)));
    assert_eq!(parse(r#""forever""#), Ok(Repeat::Forever));
    assert!(parse(r#""sometimes""#).unwrap_err().contains("unknown repeat"));
}

#[test]
fn a_duck_without_a_key_is_one_for_the_whole_run() {
    let others = |json: &str| serde_json::from_str::<OthersEffect>(json).unwrap();
    let always = others(r#"{ "effect": "duck" }"#);
    assert_eq!(always.key, None);
    assert!(!serde_json::to_string(&always).unwrap().contains("key"), "nor is one written");
    assert_eq!(others(r#"{ "effect": "duck", "key": {} }"#).key, Some(DuckKey::default()));
    let key = DuckKey { threshold_db: -25.0, low_cut: false, ..DuckKey::default() };
    let given = others(r#"{ "effect": "duck", "key": { "threshold_db": -25.0, "low_cut": false } }"#);
    assert_eq!(given.key, Some(key));
    assert_eq!(others(&serde_json::to_string(&given).unwrap()), given);
    assert_eq!(Exclusive { on: true, ..Exclusive::default() }.effect().key, None);
}

#[test]
fn a_key_is_brought_into_its_ranges() {
    let wild = DuckKey {
        threshold_db: 6.0,
        hysteresis_db: -1.0,
        attack: 1e9,
        hold: f64::NAN,
        release: f64::NEG_INFINITY,
        low_cut: false,
    };
    let tame = DuckKey {
        threshold_db: 0.0,
        hysteresis_db: 0.0,
        attack: 60.0,
        hold: 0.8,
        release: 0.0,
        low_cut: false,
    };
    assert_eq!((wild.clamped(), DuckKey::default().clamped()), (tame, DuckKey::default()));
}

/// Before its end only if that is known.
#[test]
fn a_live_cue_offers_the_points_it_has() {
    let live = |duration| Cue::new(CueKind::Live(LiveCue { duration, ..LiveCue::new("mic") }));
    let before = [FollowKind::BeforeEnd, FollowKind::BeforeFadeOut];
    let has = |cue: &Cue| before.map(|kind| cue.kind.follow_points().contains(&kind));
    assert_eq!((has(&live(Some(5.0))), has(&live(None))), ([true; 2], [false; 2]));
    let mut open = live(None);
    open.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.0 });
    assert_eq!(open.shown_follow(), FollowWhen::End);
}

/// Whatever is stored, the inspector's list has an entry for it.
#[test]
fn every_type_shows_a_point_it_offers() {
    let points = [
        FollowWhen::default(),
        FollowWhen::AfterFadeIn,
        FollowWhen::BeforeFadeOut,
        FollowWhen::BeforeEnd { secs: 2.0 },
        FollowWhen::AfterEnd { secs: 2.0 },
        FollowWhen::LoopExit { of: None },
    ];
    let mut cues = vec![
        sound(0.0),
        Cue::new(CueKind::Wait(WaitCue { duration: 1.0 })),
        Cue::new(CueKind::Midi(MidiCue { messages: Vec::new() })),
    ];
    let controls = [ControlKind::Rate, ControlKind::ExitLoop, ControlKind::Pause];
    cues.extend(controls.map(|kind| Cue::new(CueKind::control(kind, Targets::Cues(Vec::new())))));
    for cue in &mut cues {
        for at in points {
            cue.follow = Follow::new(at);
            let shown = FollowKind::of(cue.shown_follow());
            assert!(cue.kind.follow_points().contains(&shown), "{}: {at:?}", cue.kind.type_name());
        }
    }
    let rate = &mut cues[3];
    rate.follow = Follow::new(FollowWhen::BeforeEnd { secs: 2.0 });
    assert_eq!(rate.effective_follow(), rate.follow.when, "it takes its time, as a volume cue");
}

#[test]
fn follow_points_keep_their_seconds() {
    assert_eq!(sound(0.0).kind.follow_points().len(), 7);
    assert_eq!(FollowKind::After.point(FollowWhen::BeforeEnd { secs: 3.0 }), FollowWhen::After { secs: 3.0 });
    assert_eq!(FollowKind::BeforeEnd.point(FollowWhen::End), FollowWhen::BeforeEnd { secs: 2.0 });
    assert_eq!(FollowKind::After.point(FollowWhen::Start), FollowWhen::After { secs: 5.0 });
    assert_eq!(FollowKind::LoopExit.point(FollowWhen::Start), FollowWhen::LoopExit { of: None });
    let of_cue = FollowWhen::LoopExit { of: Some(CueId::new()) };
    assert_eq!(FollowKind::LoopExit.point(of_cue), of_cue);
    assert_eq!(FollowKind::of(FollowWhen::BeforeEnd { secs: 1.0 }), FollowKind::BeforeEnd);
    let mut music = sound(0.0);
    assert!(music.loop_cues().is_empty());
    if let CueKind::Sound(sound) = &mut music.kind {
        sound.loop_mode = Repeat::Forever;
    }
    assert_eq!(music.loop_cues().len(), 1);
}

/// A start cue can only start the previous cue or chosen cues; a stop cue also stops all or those of a bus.
#[test]
fn only_a_start_needs_chosen_cues() {
    let start_stop =
        |action| CueKind::StartStop(StartStopCue::new(Targets::Previous(PreviousKeyword::Previous), action));
    assert_eq!(
        start_stop(StartStopAction::Start).target_modes(false),
        [TargetMode::Previous, TargetMode::Cues]
    );
    let all = [TargetMode::Previous, TargetMode::Cues, TargetMode::All, TargetMode::Bus];
    assert_eq!(start_stop(StartStopAction::Stop).target_modes(false), all);
}
#[test]
fn only_fades_to_a_level_or_by_a_step_offer_the_fader_of_a_bus() {
    let offers = |kind: &CueKind| kind.target_modes(false).contains(&TargetMode::BusFader);
    let others = [
        ControlKind::StartStop,
        ControlKind::Pause,
        ControlKind::Pan,
        ControlKind::Rate,
        ControlKind::Position,
        ControlKind::ExitLoop,
        ControlKind::Reset,
        ControlKind::Stopwatch,
    ];
    for kind in others {
        assert!(!offers(&CueKind::control(kind, Targets::All(AllKeyword::All))), "{kind:?}");
    }
    for (action, offered) in
        [(VolumeAction::FadeOut, false), (VolumeAction::FadeTo, true), (VolumeAction::FadeBy, true)]
    {
        let mut kind = CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All));
        let CueKind::Volume(control) = &mut kind else { panic!() };
        control.action = action;
        assert_eq!(offers(&kind), offered, "{action:?}");
    }
}
#[test]
fn a_fade_of_a_bus_keeps_the_bus_and_gets_a_time() {
    let mut fade = CueKind::control(ControlKind::Volume, Targets::Bus { bus: "foyer".into() });
    let duration = |kind: &CueKind| match kind {
        CueKind::Volume(control) => control.duration,
        _ => panic!(),
    };
    fade.pick_targets_by(TargetMode::BusFader, Some("main"));
    assert_eq!(fade.targets(), Some(&Targets::BusFader { bus_fader: "foyer".into() }));
    assert_eq!(duration(&fade), Some(3.0));
    if let CueKind::Volume(control) = &mut fade {
        control.duration = Some(0.5);
    }
    fade.pick_targets_by(TargetMode::Bus, Some("main"));
    assert_eq!(fade.targets(), Some(&Targets::Bus { bus: "foyer".into() }));
    fade.pick_targets_by(TargetMode::All, Some("main"));
    fade.pick_targets_by(TargetMode::BusFader, Some("main"));
    assert_eq!(fade.targets(), Some(&Targets::BusFader { bus_fader: "main".into() }));
    assert_eq!(duration(&fade), Some(0.5));
}

#[test]
fn a_fade_of_a_bus_drops_the_sends() {
    let mut fade = CueKind::control(ControlKind::Volume, Targets::All(AllKeyword::All));
    if let CueKind::Volume(control) = &mut fade {
        control.set_action(VolumeAction::FadeTo);
        (control.sends, control.keep_level) = (vec![BusSend::new("foyer")], true);
    }
    let left = |kind: &CueKind| match kind {
        CueKind::Volume(control) => (control.sends.len(), control.keep_level),
        _ => panic!(),
    };
    fade.pick_targets_by(TargetMode::Bus, Some("main"));
    assert_eq!(left(&fade), (1, true));
    fade.pick_targets_by(TargetMode::BusFader, Some("main"));
    assert_eq!(left(&fade), (0, false));
}
#[test]
fn a_button_offers_no_previous_cue() {
    let pause = |targets| CueKind::control(ControlKind::Pause, targets);
    let on_button = |targets| pause(targets).target_modes(true);
    let some = [TargetMode::Cues, TargetMode::All, TargetMode::Bus];
    assert_eq!(on_button(Targets::All(AllKeyword::All)), some);
    let previous = on_button(Targets::Previous(PreviousKeyword::Previous));
    assert_eq!(previous[0], TargetMode::Previous, "what it has is shown");
}

#[test]
fn marks_are_sorted_and_once() {
    assert_eq!(tidy_marks([3.0, 1.0004, 1.0, 2.5]), [1.0, 2.5, 3.0]);
}
