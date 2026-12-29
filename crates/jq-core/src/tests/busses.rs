//! Cues heard through busses and the matrix: the runner and the engine together, by the samples that come out.

use std::collections::HashMap;

use jq_engine::{END_BLEND, VoiceOut, VoiceParams, db_to_gain};

use super::*;

mod bus_effect_cues;
mod effect_cues;
mod effect_loads;
mod effect_states;
mod effects;
mod fades;
mod live;
mod loads;
mod oops;
mod sends;
mod side_chains;

/// What every file of the [`FakeLoader`] plays, all the time.
const FILE: f32 = 0.5;

fn rig_with(show: Show, settings: LocalSettings, channels: usize) -> Rig {
    let config = EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, channels) };
    let (ctl, mixer) = engine(config);
    let loader = Arc::new(FakeLoader::default());
    let settings = LocalSettings { go_lockout: 0.0, ..settings };
    let runner = Runner::new(show, PathBuf::from("media"), settings, ctl, loader.clone());
    Rig { runner, mixer, loader, t0: Instant::now(), ms: 0 }
}

/// Settings that lay each bus onto a pair, by its first channel.
fn on_pairs(pairs: &[(&str, usize)]) -> LocalSettings {
    let mut settings = LocalSettings::default();
    pairs.iter().for_each(|(bus, first)| settings.set_pair(bus, *first));
    settings
}

fn send(bus: &str, level_db: f64) -> BusSend {
    BusSend { bus: bus.into(), level_db }
}

fn on_busses(number: &str, busses: &[BusSend]) -> Cue {
    with_sound(sound(number, "len60000.wav"), |s| s.busses = busses.to_vec())
}

fn show_of(cues: Vec<Cue>, busses: &[(&str, f64)]) -> Show {
    let busses = busses.iter().map(|&(id, level_db)| Bus { level_db, ..Bus::new(id, id) }).collect();
    Show { cues, busses, ..Show::default() }
}

/// The channels at the end of `ms` more, in dB above the file, rounded to a tenth; −999 for silence.
fn levels(rig: &mut Rig, ms: u64) -> Vec<f64> {
    let heard = rig.render(ms);
    let last = &heard[heard.len() - rig.mixer.channels()..];
    last.iter()
        .map(|&s| if s == 0.0 { OFF } else { (200.0 * f64::from(s / FILE).log10()).round() / 10.0 })
        .collect()
}

const OFF: f64 = -999.0;

fn edit_show(rig: &mut Rig, edit: impl FnOnce(&mut Show)) {
    let mut show = rig.runner.show().clone();
    edit(&mut show);
    rig.runner.set_show(show);
}

fn set_sends(rig: &mut Rig, index: usize, busses: Vec<BusSend>) {
    edit_show(rig, |show| *show.cues[index].kind.busses_mut().unwrap() = busses);
}

fn route(rig: &mut Rig, edit: impl FnOnce(&mut LocalSettings)) {
    let mut settings = rig.runner.settings().clone();
    edit(&mut settings);
    rig.runner.set_settings(settings);
}

fn unheard(rig: &mut Rig) -> Vec<(String, usize)> {
    let unheard = |notice| match notice {
        Notice::NotHeard { cue, others } => Some((cue.number, others)),
        Notice::EngineFailed { error } => panic!("{error:?}"),
        _ => None,
    };
    rig.runner.take_notices().into_iter().filter_map(unheard).collect()
}

/// The show of a program up to 0.10: its cues are heard on the same channels as straight to the pair, sample by sample.
#[test]
fn a_converted_show_sounds_as_straight_to_its_channels() {
    for (first, channels) in [(1, 2), (3, 4), (2, 5)] {
        let mut cue = with_sound(sound("1", "len300.wav"), |s| {
            (s.volume_db, s.pan, s.fade_in) = (-4.0, 0.3, 0.05);
            s.busses = vec![send("hall", 0.0)];
        });
        cue.others = None;
        let show = show_of(vec![cue], &[("main", 0.0), ("hall", 0.0)]);
        let mut rig = rig_with(show, on_pairs(&[("hall", first)]), channels);
        rig.act(Action::Go);
        let heard = rig.render(400);

        let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, vec![FILE; 600])));
        (p.gain, p.pan) = (db_to_gain(-4.0), 0.3);
        p.out = VoiceOut::Direct(first - 1);
        p.fade_in_frames = 50;
        p.fade_in_curve = rig.runner.preview_sound(rig.runner.show().cues[0].id).unwrap().fade_in_curve;
        p.end_blend_frames = END_BLEND.as_millis() as u32;
        let (mut ctl, mut mixer) = engine(EngineConfig::new(RATE, channels));
        ctl.play(p).unwrap();
        let mut direct = vec![0.0; 400 * channels];
        mixer.process(&mut direct);
        assert_eq!(heard, direct, "{first} of {channels}");
        assert!(heard.iter().any(|s| *s > 0.1));
        assert!(unheard(&mut rig).is_empty());
    }
}

#[test]
fn sends_bus_levels_and_crosspoints_add_up() {
    let cue = on_busses("1", &[send("main", 0.0), send("foyer", -6.0), send("side", SILENCE_DB)]);
    let show = show_of(vec![cue], &[("main", -3.0), ("foyer", 2.0), ("side", 0.0)]);
    let mut settings = on_pairs(&[("side", 5)]);
    let crosspoint = |side, channel, db| Route { side, channel, level_db: db };
    settings.output_routing.insert(
        "foyer".into(),
        vec![
            crosspoint(BusSide::Left, 3, -10.0),
            crosspoint(BusSide::Right, 4, 6.0),
            crosspoint(BusSide::Left, 4, SILENCE_DB),
        ],
    );
    let mut rig = rig_with(show, settings, 6);
    rig.act(Action::Go);
    let heard = rig.render(10);
    assert!((heard[0] / FILE - db_to_gain(-3.0)).abs() < 1e-6, "right from the first sample: {}", heard[0]);
    assert_eq!(levels(&mut rig, 50), [-3.0, -3.0, -14.0, 2.0, OFF, OFF]);
}

/// The levels of the channels and of the whole matrix lie over every crosspoint, also while a cue plays, and glide.
#[test]
fn channels_and_the_matrix_have_levels_of_their_own() {
    let cues =
        vec![on_busses("1", &[send("main", 0.0), send("foyer", 0.0)]), on_busses("2", &[send("main", 0.0)])];
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0)]);
    let mut settings = on_pairs(&[("foyer", 3)]);
    settings.output_levels.set_channel(2, -6.0);
    let mut rig = rig_with(show, settings, 4);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [0.0, -6.0, 0.0, 0.0]);
    route(&mut rig, |settings| {
        settings.output_levels.overall = -10.0;
        settings.output_levels.set_channel(3, 4.0);
        settings.output_levels.set_channel(4, SILENCE_DB);
    });
    let heard = rig.render(40);
    let steps = heard.chunks(4).map(|frame| frame[0]).collect::<Vec<_>>();
    assert!(steps.windows(2).all(|s| s[1] <= s[0] && s[0] - s[1] < 0.03), "{steps:?}");
    assert_eq!(levels(&mut rig, 10), [-10.0, -16.0, -6.0, OFF]);
    // All silent: a cue that starts then is not heard, and that is said.
    route(&mut rig, |settings| settings.output_levels.overall = SILENCE_DB);
    assert_eq!(levels(&mut rig, 50), [OFF; 4]);
    assert!(unheard(&mut rig).is_empty());
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(unheard(&mut rig), [("2".to_owned(), 0)]);
}

/// A matrix that is tried, its crosspoints and the levels over them, is heard in place of the settings' until it is
/// taken back, also when settings are set and on a reopened device.
#[test]
fn a_tried_matrix_is_heard_until_taken_back() {
    let show = show_of(vec![on_busses("1", &[send("main", 0.0)])], &[("main", 0.0)]);
    let mut settings = LocalSettings::default();
    settings.output_levels.set_channel(2, -6.0);
    let mut rig = rig_with(show, settings.clone(), 4);
    rig.act(Action::Go);
    let tried = |first: usize, overall: f64| {
        let mut settings = on_pairs(&[("main", first)]);
        settings.output_levels.overall = overall;
        Some(OutputMatrix::of(&settings))
    };
    rig.runner.hear_matrix(tried(3, -10.0));
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, -10.0, -10.0]);
    assert!(OutputMatrix::of(&settings).is_of(rig.runner.settings()));
    route(&mut rig, |settings| settings.output_levels.set_channel(2, -20.0));
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, -10.0, -10.0]);
    let mut next = rig_with(rig.runner.show().clone(), rig.runner.settings().clone(), 4);
    rig.runner.hear_matrix(None);
    assert_eq!(levels(&mut rig, 50), [0.0, -20.0, OFF, OFF]);

    rig.runner.hear_matrix(tried(3, -3.0));
    rig.runner.carry_over(&mut next.runner);
    next.act(Action::SetPlayhead(next.runner.show().cues[0].id));
    next.act(Action::Go);
    assert_eq!(levels(&mut next, 50), [OFF, OFF, -3.0, -3.0]);
}

/// Nothing is heard on the pilot tone's channel for as long as it is one, whatever is routed there or tried; the settings
/// stay as they are.
#[test]
fn a_pilot_tones_channel_is_kept_free_of_busses() {
    let show = show_of(vec![on_busses("1", &[send("main", 0.0)])], &[("main", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("main", 3)]), 4);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, 0.0, 0.0]);
    let routing = rig.runner.settings().output_routing.clone();
    route(&mut rig, |settings| {
        settings.redundancy.role = RedundancyRole::Primary;
        settings.redundancy.tone = PilotTone { on: true, channel: Some(4), ..PilotTone::default() };
    });
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, 0.0, OFF]);
    let mut tried = on_pairs(&[("main", 4)]);
    tried.output_levels.overall = -10.0;
    rig.runner.hear_matrix(Some(OutputMatrix::of(&tried)));
    assert_eq!(levels(&mut rig, 50), [OFF; 4]);
    rig.runner.hear_matrix(None);
    assert_eq!(rig.runner.settings().output_routing, routing);
    route(&mut rig, |settings| settings.redundancy.tone.on = false);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, 0.0, 0.0]);
}

/// A send lifts a cue to the show's maximum at most, also when that is lowered while the cue runs.
#[test]
fn a_send_never_exceeds_the_shows_maximum() {
    let quiet = with_sound(on_busses("1", &[send("main", 12.0)]), |s| s.volume_db = -20.0);
    let loud = with_sound(on_busses("2", &[send("foyer", 12.0)]), |s| s.volume_db = -5.0);
    let mut show = show_of(vec![quiet, loud], &[("main", 0.0), ("foyer", 0.0)]);
    show.level_limits.max_db = 0.0;
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [-8.0, -8.0, 0.0, 0.0]);
    edit_show(&mut rig, |show| show.level_limits.max_db = -4.0);
    assert_eq!(levels(&mut rig, 50), [-8.0, -8.0, -4.0, -4.0]);
    // A cue deleted while it runs keeps its busses, but the maximum counts for it too.
    edit_show(&mut rig, |show| {
        show.cues.pop();
        show.level_limits.max_db = -10.0;
    });
    assert_eq!(levels(&mut rig, 50), [-10.0, -10.0, -10.0, -10.0]);
}

/// Targeting goes by what is heard: a cue on an unknown bus is one on the main bus.
#[test]
fn an_unknown_bus_is_heard_on_main_once() {
    let main = Targets::Bus { bus: "main".into() };
    let cues = vec![on_busses("1", &[send("a", -6.0), send("b", 0.0)]), stop_cue("2", main)];
    let mut rig = rig_with(show_of(cues, &[("main", 0.0)]), LocalSettings::default(), 2);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [-6.0, -6.0]);
    set_sends(&mut rig, 0, vec![send("a", 0.0), send("main", -9.0)]);
    assert_eq!(levels(&mut rig, 50), [-9.0, -9.0]);
    // The bus comes: the running cue goes there.
    route(&mut rig, |settings| settings.set_pair("a", 5));
    edit_show(&mut rig, |show| show.busses.push(Bus::new("a", "A")));
    set_sends(&mut rig, 0, vec![send("a", 0.0)]);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF], "on channels 5/6");
    assert!(unheard(&mut rig).is_empty(), "only told when a cue starts");
    edit_show(&mut rig, |show| show.busses.truncate(1));
    assert_eq!(levels(&mut rig, 100), [0.0, 0.0]);
    rig.act(Action::Go);
    rig.run(50);
    assert!(rig.active().is_empty());
}

#[test]
fn busses_beyond_the_64_are_silent_and_said_so() {
    let names: Vec<String> = (0..70).map(|i| format!("b{i}")).collect();
    let cues = vec![on_busses("1", &[send("b69", 0.0)]), on_busses("2", &[send("b62", 0.0)])];
    let mut show = show_of(cues, &names.iter().map(|id| (id.as_str(), 0.0)).collect::<Vec<_>>());
    show.busses.push(Bus::new("main", "Main"));
    let mut rig = rig_with(show, LocalSettings::default(), 2);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF]);
    assert_eq!(unheard(&mut rig), [("1".to_owned(), 0)]);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [0.0, 0.0]);
    assert!(unheard(&mut rig).is_empty());
    // Moved up among the 64, it gets the slot of the one that drops out, once nothing uses that any more.
    edit_show(&mut rig, |show| show.busses.swap(0, 69));
    assert_eq!(levels(&mut rig, 100), [6.0, 6.0], "both cues");
}

#[test]
fn running_cues_follow_their_sends_and_the_busses_levels() {
    let mut list = playlist("1", &["len200.wav", "len60000.wav"], 0.0, false);
    *list.kind.busses_mut().unwrap() = vec![send("main", 0.0)];
    let on_foyer = stop_cue("2", Targets::Bus { bus: "foyer".into() });
    let show = show_of(vec![list, on_foyer], &[("main", 0.0), ("foyer", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [0.0, 0.0, OFF, OFF]);
    // Smoothly, over 20 ms.
    set_sends(&mut rig, 0, vec![send("main", -12.0), send("foyer", -3.0)]);
    let heard = rig.render(40);
    let steps = heard.chunks(4).map(|frame| frame[0]).collect::<Vec<_>>();
    assert!(steps.windows(2).all(|s| s[1] <= s[0] && s[0] - s[1] < 0.03), "{steps:?}");
    assert_eq!(levels(&mut rig, 10), [-12.0, -12.0, -3.0, -3.0]);
    // The next item goes there too, and a slider being dragged is heard.
    rig.run(200);
    assert_eq!(levels(&mut rig, 10), [-12.0, -12.0, -3.0, -3.0]);
    let mut dragged = rig.runner.show().cues[0].clone();
    *dragged.kind.busses_mut().unwrap() = vec![send("foyer", -20.0)];
    assert!(rig.runner.live_edit(dragged));
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, -20.0, -20.0]);

    edit_show(&mut rig, |show| show.busses[1].level_db = 4.0);
    let heard = rig.render(40);
    let steps = heard.chunks(4).map(|frame| frame[2]).collect::<Vec<_>>();
    assert!(steps.windows(2).all(|s| s[1] >= s[0] && s[1] - s[0] < 0.03), "{steps:?}");
    assert_eq!(levels(&mut rig, 10), [OFF, OFF, -16.0, -16.0]);
    // Above the show's maximum and at its minimum, as a file edited by hand can have it.
    edit_show(&mut rig, |show| show.busses[1].level_db = 30.0);
    assert_eq!(levels(&mut rig, 50)[2], -14.0);
    edit_show(&mut rig, |show| show.busses[1].level_db = -60.0);
    assert_eq!(levels(&mut rig, 50)[2], OFF);
    // It is a cue of the foyer now.
    rig.act(Action::Go);
    rig.run(50);
    assert!(rig.active().is_empty());
}

#[test]
fn new_routing_is_heard_at_once_and_reordered_busses_keep_playing() {
    let cues = vec![on_busses("1", &[send("main", 0.0)]), on_busses("2", &[send("foyer", -6.0)])];
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0), ("side", -9.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [0.0, 0.0, -6.0, -6.0]);
    edit_show(&mut rig, |show| show.busses.reverse());
    let heard = rig.render(50);
    assert!(heard.chunks(4).all(|frame| frame == &heard[..4]), "nothing moves");
    route(&mut rig, |settings| {
        settings.set_pair("main", 3);
        settings.set_pair("foyer", 1);
    });
    assert_eq!(levels(&mut rig, 50), [-6.0, -6.0, 0.0, 0.0]);
    // Set again right after another, while that one still takes over: the newest counts.
    for first in [1, 3, 1] {
        route(&mut rig, |settings| settings.set_pair("main", first));
    }
    route(&mut rig, |settings| settings.output_routing.insert("foyer".into(), Vec::new()).map_or((), drop));
    assert_eq!(levels(&mut rig, 100), [0.0, 0.0, OFF, OFF]);
}

/// The slot of a removed bus is another's only after the last voice on it, and with that one's level and channels.
#[test]
fn a_slot_is_given_on_only_once_no_voice_uses_it() {
    let names: Vec<String> = (1..64).map(|i| format!("b{i}")).collect();
    let mut busses = vec![("main", 0.0)];
    busses.extend(names.iter().map(|id| (id.as_str(), -10.0)));
    let cues = vec![on_busses("1", &[send("b5", 0.0)]), on_busses("2", &[send("new", 0.0)])];
    let mut rig = rig_with(show_of(cues, &busses), on_pairs(&[("b5", 3), ("new", 5)]), 6);
    let id = id_of(&rig, "1");
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, -10.0, -10.0, OFF, OFF]);

    // Cue 1 and its bus are deleted while it plays, a new bus comes: all slots are taken.
    edit_show(&mut rig, |show| {
        show.cues.remove(0);
        show.busses.retain(|bus| bus.id != "b5");
        show.busses.push(Bus::new("new", "New"));
    });
    rig.act(Action::SetPlayhead(id_of(&rig, "2")));
    rig.act(Action::Go);
    let alone = [OFF, OFF, -10.0, -10.0, OFF, OFF];
    assert_eq!(levels(&mut rig, 100), alone, "cue 1 goes on; cue 2 waits for a place, silent");
    assert_eq!(unheard(&mut rig), [("2".to_owned(), 0)]);

    rig.act(Action::StopCue(id));
    let heard = rig.render(200);
    // Nothing of either on the other's channels, nor cue 2 at the level of the old bus once it has faded in.
    let frames: Vec<&[f32]> = heard.chunks(6).collect();
    assert!(frames.iter().skip(20).all(|frame| frame[2] == 0.0 && frame[3] == 0.0));
    assert_eq!(levels(&mut rig, 10), [OFF, OFF, OFF, OFF, 0.0, 0.0]);
}

/// Without a voice on it, a slot goes from one bus to the next while the matrix takes over: never a sample of the new
/// bus on the old one's channels.
#[test]
fn a_new_bus_is_never_heard_on_the_channels_of_the_one_before() {
    let names: Vec<String> = (1..64).map(|i| format!("b{i}")).collect();
    let mut busses = vec![("main", 0.0)];
    busses.extend(names.iter().map(|id| (id.as_str(), 0.0)));
    let cues = vec![on_busses("1", &[send("main", 0.0)]), on_busses("2", &[send("new", 0.0)])];
    let mut rig = rig_with(show_of(cues, &busses), on_pairs(&[("b7", 3), ("new", 5)]), 6);
    rig.act(Action::Go);
    rig.run(50);
    // A matrix on its way already, so that the next one has to wait.
    route(&mut rig, |settings| settings.set_pair("b9", 3));
    edit_show(&mut rig, |show| {
        show.busses.retain(|bus| bus.id != "b7");
        show.busses.push(Bus::new("new", "New"));
    });
    rig.act(Action::Go);
    let heard = rig.render(200);
    assert!(heard.chunks(6).all(|frame| frame[2] == 0.0 && frame[3] == 0.0));
    assert_eq!(levels(&mut rig, 10), [0.0, 0.0, OFF, OFF, 0.0, 0.0]);
}

#[test]
fn a_reopened_device_has_the_levels_and_the_routing_from_the_first_sample() {
    let show = || show_of(vec![on_busses("1", &[send("foyer", -3.0)])], &[("main", 0.0), ("foyer", 0.0)]);
    let mut old = rig_with(show(), on_pairs(&[("foyer", 1)]), 2);
    old.run(20);
    edit_show(&mut old, |show| show.busses[1].level_db = -7.0);
    route(&mut old, |settings| settings.set_pair("foyer", 3));
    old.run(50);
    let mut new = rig_with(old.runner.show().clone(), old.runner.settings().clone(), 4);
    old.runner.carry_over(&mut new.runner);
    new.act(Action::Go);
    let first = new.render(10)[2];
    assert!((first / FILE - db_to_gain(-10.0)).abs() < 1e-6, "{first}");
    assert_eq!(levels(&mut new, 50), [OFF, OFF, -10.0, -10.0]);
}

/// A device that stands still takes no commands until the queue is full: what was lost goes out once it runs again.
#[test]
fn what_a_full_queue_had_no_room_for_is_sent_later() {
    let cues = vec![on_busses("1", &[send("main", 0.0)])];
    let mut rig = rig_with(show_of(cues, &[("main", 0.0), ("foyer", 0.0)]), on_pairs(&[]), 4);
    rig.act(Action::Go);
    rig.run(50);
    let pan = |rig: &mut Rig, pan: f64| {
        let mut cue = rig.runner.show().cues[0].clone();
        if let CueKind::Sound(s) = &mut cue.kind {
            s.pan = pan;
        }
        rig.runner.live_edit(cue);
    };
    (0..3000).for_each(|i| pan(&mut rig, f64::from(i % 2) / 10.0));
    let failed = |rig: &mut Rig| {
        let notices = rig.runner.take_notices();
        notices.iter().filter(|n| matches!(n, Notice::EngineFailed { .. })).count()
    };
    assert!(failed(&mut rig) > 0, "full");
    edit_show(&mut rig, |show| {
        *show.cues[0].kind.busses_mut().unwrap() = vec![send("foyer", -4.0)];
        show.busses[1].level_db = -5.0;
    });
    route(&mut rig, |settings| settings.set_pair("foyer", 3));
    assert!(failed(&mut rig) > 0);
    let now = rig.now();
    (0..5).for_each(|_| rig.runner.tick(now));
    assert_eq!(failed(&mut rig), 0, "said once, not with every try");
    rig.run(100);
    pan(&mut rig, 0.5);
    pan(&mut rig, 0.0);
    assert_eq!(levels(&mut rig, 100), [OFF, OFF, -9.0, -9.0]);
    assert_eq!(failed(&mut rig), 0);
}

#[test]
fn a_cue_that_reaches_no_channel_plays_on_and_is_named() {
    let chained =
        |number: &str, bus: &str| with_follow(on_busses(number, &[send(bus, 0.0)]), FollowWhen::Start);
    let quiet = with_sound(on_busses("5", &[send("main", 0.0)]), |s| s.volume_db = SILENCE_DB);
    let mut list = playlist("6", &["len50.wav", "len50.wav"], 0.0, false);
    *list.kind.busses_mut().unwrap() = vec![send("far", 0.0)];
    let cues = vec![
        chained("1", "far"),
        chained("2", "main"),
        chained("3", "off"),
        on_busses("4", &[send("nowhere", 0.0), send("main", SILENCE_DB)]),
        quiet,
        list,
        on_busses("7", &[send("half", 0.0)]),
    ];
    let busses = [("main", 0.0), ("far", 0.0), ("off", SILENCE_DB), ("nowhere", 0.0), ("half", 0.0)];
    let mut settings = on_pairs(&[("far", 3), ("half", 2)]);
    settings.output_routing.insert("nowhere".into(), Vec::new());
    let mut rig = rig_with(show_of(cues, &busses), settings, 2);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["1", "2", "3", "4"], "all of them play");
    assert_eq!(unheard(&mut rig), [("1".to_owned(), 2)], "one notice for all");
    rig.act(Action::Go);
    rig.run(50);
    assert!(unheard(&mut rig).is_empty(), "its own volume may be raised yet");
    rig.act(Action::Go);
    rig.run(200);
    assert_eq!(unheard(&mut rig), [("6".to_owned(), 0)], "not again for the next item");
    rig.act(Action::Go);
    assert!(unheard(&mut rig).is_empty(), "one channel is enough");

    // Loaded at a time it says so as well.
    rig.act(Action::StopAll);
    rig.run(50);
    let (now, cue) = (rig.now(), id_of(&rig, "1"));
    rig.runner.set_file_lengths(HashMap::from([(Path::new("media").join("len60000.wav"), 60.0)]));
    rig.runner.control(Control::LoadAt { cue: Some(cue), secs: 1.0 }, now);
    assert_eq!(unheard(&mut rig), [("1".to_owned(), 2)]);
}

/// A cue started at a time is heard on its busses, those of the fast-forward's voices.
#[test]
fn a_cue_started_at_a_time_goes_to_its_busses() {
    let show = show_of(vec![on_busses("1", &[send("foyer", -3.0)])], &[("main", 0.0), ("foyer", -2.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.runner.set_file_lengths(HashMap::from([(Path::new("media").join("len60000.wav"), 60.0)]));
    let (now, cue) = (rig.now(), id_of(&rig, "1"));
    rig.runner.control(Control::LoadAt { cue: Some(cue), secs: 1.0 }, now);
    assert_eq!(levels(&mut rig, 50), [OFF; 4], "paused");
    set_sends(&mut rig, 0, vec![send("foyer", 1.0)]);
    rig.act(Action::Go);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, -1.0, -1.0]);
}

#[test]
fn a_preview_goes_past_the_busses() {
    let cue = on_busses("1", &[send("main", -20.0)]);
    let id = cue.id;
    let mut settings = on_pairs(&[]);
    settings.output_routing.insert("main".into(), Vec::new());
    settings.preview_channel = Some(3);
    let mut rig = rig_with(show_of(vec![cue], &[("main", SILENCE_DB)]), settings, 4);
    rig.act(Action::Preview(id));
    wait_preview_playing(&mut rig);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, 0.0, 0.0]);
    route(&mut rig, |settings| settings.set_pair("main", 3));
    edit_show(&mut rig, |show| show.busses[0].level_db = -6.0);
    assert_eq!(levels(&mut rig, 50), [OFF, OFF, 0.0, 0.0]);
    assert!(unheard(&mut rig).is_empty());
}
