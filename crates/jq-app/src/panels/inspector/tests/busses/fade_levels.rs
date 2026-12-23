//! The levels a volume cue fades: the cue level and its targets' sends.

use jq_show::VolumeAction;

use super::*;

const BUSSES: [&str; 3] = ["main", "side", "foyer"];

/// A volume cue on `targets` with these fields besides.
fn fade(number: &str, targets: serde_json::Value, fields: serde_json::Value) -> Cue {
    let mut kind = serde_json::json!({ "type": "volume", "targets": targets, "action": "fade_to",
        "volume_db": -6.0, "duration": 3.0 });
    kind.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    cue_of(number, kind)
}

fn no_fields() -> serde_json::Value {
    serde_json::json!({})
}

/// The inspector on `fades`, which come after `sounds` in the show.
fn on_fades(sounds: Vec<Cue>, fades: Vec<Cue>, cx: &mut TestAppContext) -> Rig {
    let ids: Vec<_> = fades.iter().map(|cue| cue.id).collect();
    let rig = rig(sounds.into_iter().chain(fades).collect(), &BUSSES, cx);
    select(&rig.store, &ids, cx);
    frame(rig.window, cx);
    rig
}

fn find(rig: &Rig, id: impl Into<ElementId>, cx: &mut TestAppContext) -> bool {
    let id = id.into();
    in_window(rig, cx, |window, _| window.try_find(id).is_some())
}

/// The one changed cue: its cue level (`None`: left alone) and its sends.
fn one(rig: &Rig, cx: &mut TestAppContext) -> (Option<f64>, Vec<BusSend>) {
    let [fade] = &changed(rig, cx)[..] else { panic!("one cue") };
    levels(fade)
}

fn levels(fade: &jq_show::VolumeCue) -> (Option<f64>, Vec<BusSend>) {
    let level = fade.fades_level().then(|| fade.volume_db.unwrap_or(SILENCE_DB));
    (level, fade.sends.clone())
}

/// What is said under line `at`.
fn note(rig: &Rig, at: usize, cx: &mut TestAppContext) -> Option<String> {
    in_window(rig, cx, |window, _| window.within(line(at)).try_find("send-note")?.label().map(str::to_owned))
}

fn click(rig: &Rig, id: &'static str, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| window.click(id, cx));
}

fn remove_cue_level(rig: &Rig, cx: &mut TestAppContext) {
    in_window(rig, cx, |window, cx| window.within("cue-level").click("send-remove", cx));
}

#[gpui_kit::test]
fn sends_are_added_set_changed_and_removed(cx: &mut TestAppContext) {
    let rain = on("1", &[send("side", -4.0), send("foyer", 2.0)]);
    let rig = on_fades(vec![rain], vec![fade("2", "previous".into(), no_fields())], cx);
    // Only the cue level: the one number, as without sends.
    assert!(find(&rig, row(t!("effect.target_level")), cx) && !find(&rig, "cue-level", cx));
    for id in ["slider", "send-remove", "cue-level-add"] {
        assert!(!find(&rig, id, cx), "{id}");
    }

    // The first bus its target goes to, at the level saved there.
    add(&rig, cx);
    assert_eq!(one(&rig, cx), (Some(-6.0), vec![send("side", -4.0)]));
    assert!(find(&rig, row(t!("fade_levels.levels")), cx) && !find(&rig, row(t!("effect.target_level")), cx));
    in_window(&rig, cx, |window, _| {
        let own = window.within("cue-level");
        assert_eq!(own.find("send-level-shown").label(), Some(db(Some(-6.0)).as_str()));
        assert_eq!(own.find("send-remove").label(), Some(t!("fade_levels.remove_cue").as_str()));
        let side = window.within(line(0));
        assert_eq!(side.find("send-level-shown").label(), Some(db(Some(-4.0)).as_str()));
        assert_eq!(side.find("send-remove").label(), Some(t!("fade_levels.remove", bus = "SIDE").as_str()));
    });
    add(&rig, cx);
    assert_eq!(one(&rig, cx).1, [send("side", -4.0), send("foyer", 2.0)]);
    remove(&rig, 1, cx);
    changed(&rig, cx);

    in_window(&rig, cx, |window, cx| window.within(line(0)).click("slider-mode", cx));
    type_level(&rig, 0, "50", cx);
    assert_eq!(one(&rig, cx), (Some(-6.0), vec![send("side", BusSend::MAX_DB)]));
    assert_eq!(pick(&rig, 0, "MAIN", cx), ["MAIN", "SIDE", "FOYER"]);
    assert_eq!(one(&rig, cx).1, [send("main", BusSend::MAX_DB)]);
    remove(&rig, 0, cx);
    assert_eq!(one(&rig, cx), (Some(-6.0), vec![]));
    assert!(find(&rig, row(t!("effect.target_level")), cx), "as at the start");
}

/// The cue level can go once a send is there; the last line stays. It comes back at the level its target has.
#[gpui_kit::test]
fn the_cue_level_is_removed_and_added_back(cx: &mut TestAppContext) {
    let mut rain = on("1", &[send("side", -4.0)]);
    if let CueKind::Sound(sound) = &mut rain.kind {
        sound.volume_db = -8.0;
    }
    let both = serde_json::json!({ "sends": [{ "bus": "side" }] });
    let rig = on_fades(vec![rain], vec![fade("2", "previous".into(), both)], cx);
    remove_cue_level(&rig, cx);
    assert_eq!(one(&rig, cx), (None, vec![send("side", 0.0)]));
    assert!(!find(&rig, "cue-level", cx) && !find(&rig, "send-remove", cx), "the last one stays");
    assert!(has(&rig, 0, "slider", cx), "its level shows at 0 dB too");
    click(&rig, "cue-level-add", cx);
    assert_eq!(one(&rig, cx), (Some(-8.0), vec![send("side", 0.0)]));
    assert!(!find(&rig, "cue-level-add", cx));
    remove(&rig, 0, cx);
    assert_eq!(one(&rig, cx), (Some(-8.0), vec![]));
}

/// The cue level's slider ends at the show's limits; one without a level is silence.
#[gpui_kit::test]
fn the_cue_level_has_the_limits_of_the_show(cx: &mut TestAppContext) {
    let fields = serde_json::json!({ "volume_db": null, "sends": [{ "bus": "main" }] });
    let rig = on_fades(vec![], vec![fade("1", "all".into(), fields)], cx);
    in_window(&rig, cx, |window, cx| {
        let mut own = window.within("cue-level");
        assert_eq!(own.find("send-level-shown").label(), Some(db(None).as_str()));
        own.click("slider-mode", cx);
    });
    in_window(&rig, cx, |window, cx| {
        window.within("cue-level").click("number-field", cx);
        window.render_frame(cx);
        window.press(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, cx);
        window.input("50", cx);
        window.blur(cx);
        window.render_frame(cx);
    });
    let max = jq_show::LevelLimits::default().max_db;
    assert_eq!(one(&rig, cx), (Some(max), vec![send("main", 0.0)]));
}

/// A step is a number with a sign, for a send up to the largest step, and starts at 0.
#[gpui_kit::test]
fn a_step_cue_has_steps_for_its_sends(cx: &mut TestAppContext) {
    let step = serde_json::json!({ "action": "fade_by", "volume_db": 3.0 });
    let rig = on_fades(vec![on("1", &[send("side", -4.0)])], vec![fade("2", "previous".into(), step)], cx);
    assert!(find(&rig, row(t!("effect.step")), cx));
    add(&rig, cx);
    assert_eq!(one(&rig, cx), (Some(3.0), vec![send("side", 0.0)]));
    assert!(find(&rig, row(t!("fade_levels.steps")), cx) && !find(&rig, "slider", cx));
    type_level(&rig, 0, "-3", cx);
    assert_eq!(one(&rig, cx).1, [send("side", -3.0)]);
    type_level(&rig, 0, "500", cx);
    assert_eq!(one(&rig, cx).1, [send("side", jq_show::VolumeCue::STEP_DB)]);
    remove_cue_level(&rig, cx);
    assert_eq!(one(&rig, cx).0, None);
    click(&rig, "cue-level-add", cx);
    assert_eq!(one(&rig, cx).0, Some(0.0));
}

/// Each line changes the cues that have it, and every cue keeps something to fade.
#[gpui_kit::test]
fn several_fades_keep_something_to_fade(cx: &mut TestAppContext) {
    let sounds = vec![on("1", &[send("side", -4.0)]), on("2", &[send("side", -5.0)])];
    let (first, second) = (serde_json::json!([sounds[0].id]), serde_json::json!([sounds[1].id]));
    let only_send = serde_json::json!({ "keep_level": true, "sends": [{ "bus": "main", "level_db": -1.0 }] });
    let fades = vec![fade("3", first, no_fields()), fade("4", second, only_send)];
    let rig = on_fades(sounds, fades, cx);
    let all = |cx: &mut TestAppContext| -> Vec<_> { changed(&rig, cx).iter().map(levels).collect() };
    let some = t!("sends.some", count = 1, total = 2);
    in_window(&rig, cx, |window, _| {
        for id in [ElementId::from("cue-level"), line(0)] {
            let line = window.within(id);
            assert_eq!(line.find("send-some").label(), Some(some.as_str()));
            assert_eq!(line.find("send-remove").disabled(), Some(true), "each is the last of its cue");
        }
    });
    remove(&rig, 0, cx);
    remove_cue_level(&rig, cx);
    assert!(rig.sent(cx).is_empty());

    type_level(&rig, 0, "-2", cx);
    assert_eq!(all(cx), [(Some(-6.0), vec![]), (None, vec![send("main", -2.0)])]);
    // Each at the level of its own target.
    add(&rig, cx);
    let (one, two) = (send("side", -4.0), send("side", -5.0));
    assert_eq!(all(cx), [(Some(-6.0), vec![one.clone()]), (None, vec![send("main", -2.0), two.clone()])]);
    in_window(&rig, cx, |window, _| {
        // In the order of the cues.
        assert_eq!(
            window.within(line(0)).find("select-bus").label(),
            Some(t!("sends.bus", bus = "SIDE").as_str())
        );
        assert!(window.within(line(0)).try_find("number-field").is_some(), "mixed");
    });
    remove_cue_level(&rig, cx);
    assert_eq!(all(cx), [(None, vec![one.clone()]), (None, vec![send("main", -2.0), two])]);
    remove(&rig, 0, cx);
    assert_eq!(all(cx), [(None, vec![one.clone()]), (None, vec![send("main", -2.0)])], "its last stays");
    click(&rig, "cue-level-add", cx);
    assert_eq!(all(cx), [(Some(0.0), vec![one]), (Some(0.0), vec![send("main", -2.0)])]);
}

/// A line says where its bus is none a target goes to; "+ Send" takes such a bus only when no other is left.
#[gpui_kit::test]
fn a_line_without_a_target_says_so(cx: &mut TestAppContext) {
    let sounds = vec![on("1", &[send("main", 0.0)]), on("2", &[send("main", 0.0), send("side", -3.0)])];
    let chosen = serde_json::json!([sounds[0].id, sounds[1].id]);
    let fields = serde_json::json!({ "sends": [{ "bus": "main" }] });
    let rig = on_fades(sounds, vec![fade("3", chosen, fields)], cx);
    assert_eq!(note(&rig, 0, cx), None);
    add(&rig, cx);
    assert_eq!(one(&rig, cx).1[1], send("side", -3.0));
    assert_eq!(note(&rig, 1, cx), Some(t!("fade_levels.some_targets")));
    add(&rig, cx);
    assert_eq!(one(&rig, cx).1[2], send("foyer", 0.0));
    assert_eq!(note(&rig, 2, cx), Some(t!("fade_levels.no_target")));
    assert_eq!(in_window(&rig, cx, |window, _| window.find("send-add").disabled()), Some(true));

    // Without a target there is nothing to tell by; a bus the show lacks has its own warning.
    let fields = serde_json::json!({ "sends": [{ "bus": "side" }, { "bus": "gone" }] });
    let rig = on_fades(vec![], vec![fade("1", serde_json::json!([]), fields)], cx);
    assert_eq!((note(&rig, 0, cx), note(&rig, 1, cx)), (None, None));
}

/// The fader of a bus and a fade-out have no sends, nor do cues that do different things.
#[gpui_kit::test]
fn only_fades_of_cues_to_a_level_or_by_a_step_have_sends(cx: &mut TestAppContext) {
    let action = |action: &str| serde_json::json!({ "action": action });
    let bus = serde_json::json!({ "bus_fader": "main" });
    let cues = vec![
        fade("1", bus, no_fields()),
        fade("2", "all".into(), action("fade_out")),
        fade("3", "all".into(), no_fields()),
        fade("4", "all".into(), action("fade_by")),
    ];
    let ids: Vec<_> = cues.iter().map(|cue| cue.id).collect();
    let rig = on_fades(vec![], cues, cx);
    for (which, offered) in [(&ids[..1], false), (&ids[1..2], false), (&ids[2..3], true), (&ids[2..], false)]
    {
        select(&rig.store, which, cx);
        frame(rig.window, cx);
        assert_eq!(find(&rig, "send-add", cx), offered);
        assert!(!find(&rig, "cue-level", cx));
    }
    select(&rig.store, &ids[2..3], cx);
    frame(rig.window, cx);
    add(&rig, cx);
    changed(&rig, cx);
    choose(&rig, "select-action", Some(&t!("options.volume_action.fade_out")), cx);
    let [fade] = &changed(&rig, cx)[..] else { panic!() };
    assert_eq!((fade.action, fade.sends.len()), (VolumeAction::FadeOut, 0));
    assert!(!find(&rig, "cue-level", cx) && !find(&rig, "send-add", cx));
}

#[gpui_kit::test]
fn show_mode_locks_the_levels(cx: &mut TestAppContext) {
    let fields = serde_json::json!({ "sends": [{ "bus": "side" }] });
    let rig = on_fades(vec![], vec![fade("1", "all".into(), fields)], cx);
    rig.store.update(cx, |store, cx| {
        store.show.as_mut().unwrap().view.settings.show_mode = true;
        cx.notify();
    });
    remove(&rig, 0, cx);
    remove_cue_level(&rig, cx);
    add(&rig, cx);
    assert!(rig.sent(cx).is_empty());
}
