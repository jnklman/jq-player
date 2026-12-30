//! What a cue does to the others when it starts.

use super::*;

/// One cue that ducks the others: its scope, reduction, mode and fade.
#[gpui_kit::test]
fn a_cue_of_its_own_on_start_shows_its_settings(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    cue.others = Some(jq_show::OthersEffect { effect: jq_show::OthersAction::Duck, ..Default::default() });
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("select-others").is_some());
        assert!(window.within("toggle-others-scope").try_find(("toggle", 1usize)).is_some());
        assert!(window.try_find(row(t!("others_group.duck"))).is_some());
        let order = [t!("showmenu.scope"), t!("others_group.duck"), t!("others_group.mode"), t!("type.fade")]
            .map(|label| window.find(row(label)).bounds().origin.y);
        assert!(order.is_sorted(), "what the mode decides comes after it: {order:?}");
    })
    .unwrap();
}

/// A fade longer than a show may have is brought down to the longest, not refused.
#[gpui_kit::test]
fn the_fade_of_the_other_cues_ends_at_its_longest(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    let effect = jq_show::OthersAction::FadeOut;
    cue.others = Some(jq_show::OthersEffect { effect, ..Default::default() });
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.within(row(t!("type.fade"))).click("number-field", cx);
        window.render_frame(cx);
        window.dispatch_keystroke(gpui_kit::Keystroke::parse("ctrl-a").unwrap(), cx);
        window.input("700", cx);
    })
    .unwrap();
    blur(window, cx);
    let sent = updated(&rx);
    let fade = sent.last().and_then(|cue| cue.others.as_ref()).map(|others| others.fade);
    assert_eq!(fade, Some(*jq_show::OthersEffect::FADE_RANGE.end()));
}

/// A level-controlled duck has settings of its own in place of the fade; the mode gives it a key or takes it away.
#[gpui_kit::test]
fn the_mode_of_a_duck_decides_which_settings_it_shows(cx: &mut TestAppContext) {
    let mut shown = |key: Option<jq_show::DuckKey>, other: usize| {
        let mut cue = sound("1", "Rain", "main");
        let effect = jq_show::OthersAction::Duck;
        cue.others = Some(jq_show::OthersEffect { effect, key, ..Default::default() });
        let id = cue.id;
        let (window, store, rx) = harness(vec![cue], |_| {}, cx);
        select(&store, &[id], cx);
        // Tall enough for all of the group.
        cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
        let rows = cx
            .update_window(window.into(), |_, window, cx| {
                window.render_frame(cx);
                let keyed = [
                    t!("others_group.threshold"),
                    t!("others_group.attack"),
                    t!("others_group.hold"),
                    t!("others_group.release"),
                    t!("others_group.hysteresis"),
                    t!("others_group.sidechain_low_cut"),
                    t!("field.curve"),
                ]
                .map(|label| window.try_find(row(label)).is_some());
                let rows = (keyed, window.try_find(row(t!("type.fade"))).is_some());
                window.within("toggle-others-mode").click(("toggle", other), cx);
                rows
            })
            .unwrap();
        let sent = updated(&rx);
        let [cue] = sent.as_slice() else { panic!("one update: {sent:?}") };
        (rows, cue.others.as_ref().and_then(|others| others.key))
    };
    let default = Some(jq_show::DuckKey::default());
    assert_eq!(shown(None, 1), (([false; 7], true), default));
    assert_eq!(shown(default, 0), (([true; 7], false), None));
}

/// The tooltips of a duck's settings sit on the inputs, not on the free space beside them.
#[gpui_kit::test]
fn the_tooltips_of_a_duck_sit_on_its_inputs(cx: &mut TestAppContext) {
    let mut cue = sound("1", "Rain", "main");
    let (effect, key) = (jq_show::OthersAction::Duck, Some(jq_show::DuckKey::default()));
    cue.others = Some(jq_show::OthersEffect { effect, key, ..Default::default() });
    let id = cue.id;
    let (window, store, _rx) = harness(vec![cue], |_| {}, cx);
    select(&store, &[id], cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        for name in ["attack", "hold", "release", "hysteresis"] {
            let id = gpui_kit::ElementId::Name(format!("others-{name}-tip").into());
            assert_eq!(window.find(id).bounds().size.width, space(28.0), "{name}");
        }
        let control = gpui_kit::ElementId::Name(
            format!("field-control-{}", t!("others_group.sidechain_low_cut")).into(),
        );
        let (low_cut, control) = (window.find("others-low-cut-tip").bounds(), window.find(control).bounds());
        assert!(low_cut.size.width < control.size.width, "{low_cut:?} in {control:?}");
    })
    .unwrap();
}

/// The switch is there whatever the cue does to the others, for several cues as well.
#[gpui_kit::test]
fn cues_are_made_to_ignore_the_others(cx: &mut TestAppContext) {
    let cues = vec![sound("1", "Rain", "main"), sound("2", "Wind", "main")];
    let ids = [cues[0].id, cues[1].id];
    let (window, store, rx) = harness(cues, |_| {}, cx);
    select(&store, &ids, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("switch-ignore-others", cx);
    })
    .unwrap();
    let sent = edits(&rx);
    let [EditOp::UpdateCues { cues }] = sent.as_slice() else { panic!("one edit of both: {sent:?}") };
    assert!(cues.len() == 2 && cues.iter().all(|cue| cue.ignore_others), "{cues:?}");
}
