//! The curves of fades and their editor.

use super::*;

/// A sound cue (2 s fade-in, 4 s fade-out) with its fade-in's curve open in the editor.
fn curve_harness(
    libraries: Option<std::sync::Arc<jq_backend::library::Libraries>>,
    cx: &mut TestAppContext,
) -> Harness {
    let mut cue = sound("1", "Rain", "main");
    if let CueKind::Sound(sound) = &mut cue.kind {
        (sound.fade_in, sound.fade_out) = (2.0, 4.0);
    }
    let id = cue.id;
    // The test's clock stands still: the editor would never finish opening.
    cx.update(|cx| cx.set_reduce_motion(true));
    let harness = harness_with(vec![cue], |_| {}, libraries, cx);
    cx.update_window(harness.0.into(), |_, window, _| window.resize(size(px(1100.0), px(900.0)))).unwrap();
    select(&harness.1, &[id], cx);
    frame(harness.0, cx);
    in_editor(harness.0, cx, |window, cx| window.click("curve-fade-in", cx));
    cx.run_until_parked();
    harness
}

/// Does `f` and draws what comes of it. Doesn't wait for what runs in the background: an edit waits there for an answer,
/// which never comes while its request (see [`curves`]) is not taken.
fn in_editor(
    window: WindowHandle<Inspector>,
    cx: &mut TestAppContext,
    f: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(window.into(), |_, window, cx| {
        f(window, cx);
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
}

/// The fade curves of the cues sent since the last time.
fn curves(rx: &Receiver<Request>) -> Vec<jq_show::FadeCurves> {
    let sound = |op| match op {
        EditOp::UpdateCue { cue } => match cue.kind {
            CueKind::Sound(sound) => Some(sound.curves),
            _ => None,
        },
        _ => None,
    };
    edits(rx).into_iter().filter_map(sound).collect()
}

/// Made shapes and domains go into the one fade only; "Use for fade-out" mirrors the curve into the other.
#[gpui_kit::test]
fn the_curve_editor_sets_domain_and_shape(cx: &mut TestAppContext) {
    use jq_show::{FadeCurve, FadeDomain, FadeShape};
    let (window, _store, rx) = curve_harness(None, cx);
    in_editor(window, cx, |window, cx| {
        assert!(window.try_find("curve-editor").is_some(), "open");
        window.click(("curve-shape", 1usize), cx);
    });
    let sent = curves(&rx);
    assert_eq!(sent.len(), 1);
    assert_eq!((&sent[0].fade_in, &sent[0].fade_out), (&FadeCurve::DECIBEL_S, &FadeCurve::FADE_OUT));
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 2usize), cx));
    in_editor(window, cx, |window, cx| window.click("curve-mirror", cx));
    let sent = curves(&rx).pop().unwrap();
    assert_eq!(sent.fade_in, FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseIn));
    // A fade-in that begins gently is, backwards, a fade-out that ends gently.
    assert_eq!(sent.fade_out, FadeCurve::new(FadeDomain::Decibel, FadeShape::EaseOut));
    in_editor(window, cx, |window, cx| window.click("curve-reset", cx));
    assert_eq!(curves(&rx).pop().unwrap().fade_in, FadeCurve::FADE_IN);
}

/// Pulling the line draws a curve of one's own, one edit when it is let go; points are added by a double-click, moved
/// with the arrow keys and removed with Delete.
#[gpui_kit::test]
fn a_curve_is_drawn(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, PlatformInput};
    use jq_show::FadeShape;
    let (window, _store, rx) = curve_harness(None, cx);
    let points = |rx: &Receiver<Request>| {
        let mut sent = curves(rx);
        assert_eq!(sent.len(), 1, "one step of the undo history");
        match sent.pop().unwrap().fade_in.shape {
            FadeShape::Custom(points) => points,
            shape => panic!("{shape:?} is not drawn"),
        }
    };
    // Even from corner to corner first, so its middle is on the line.
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 0usize), cx));
    curves(&rx);
    // The drawn area within the axes.
    let at = |window: &mut Window, x: f32, y: f32| {
        let plot = window.find("curve-plot").bounds();
        let (width, height) = (plot.size.width - px(52.0), plot.size.height - px(28.0));
        gpui_kit::point(plot.left() + px(44.0) + width * x, plot.top() + px(8.0) + height * (1.0 - y))
    };
    in_editor(window, cx, |window, cx| {
        let (from, to) = (at(window, 0.5, 0.5), at(window, 0.5, 0.8));
        window.drag(from, to, cx);
    });
    let drawn = points(&rx);
    assert_eq!(drawn.len(), 2, "bent, no point added");
    let middle = FadeShape::Custom(drawn).at(0.5, true);
    assert!((middle - 0.8).abs() < 0.03, "the line follows the pointer: {middle}");
    // Let go outside the window, which does not hear of it: the pull ends when the pointer is back.
    in_editor(window, cx, |window, cx| {
        let (from, to, back) = (at(window, 0.5, middle as f32), at(window, 0.5, 0.6), at(window, 0.5, 0.2));
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent { position: from, click_count: 1, ..Default::default() }),
            cx,
        );
        window.render_frame(cx);
        let held =
            MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), ..Default::default() };
        window.dispatch_event(PlatformInput::MouseMove(held), cx);
        window.render_frame(cx);
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent { position: back, ..Default::default() }),
            cx,
        );
    });
    let left = FadeShape::Custom(points(&rx)).at(0.5, true);
    assert!((left - 0.6).abs() < 0.03, "where it was let go: {left}");
    in_editor(window, cx, |window, cx| window.click("curve-add", cx));
    let before = points(&rx);
    assert_eq!(before.len(), 3);
    in_editor(window, cx, |window, cx| {
        // Selected already; a click on the point gives the plot the keys.
        let place = at(window, before[1].x as f32, before[1].y as f32);
        window.drag(place, place, cx);
        window.press("down", cx);
    });
    let moved = points(&rx);
    assert!((before[1].y - moved[1].y - 0.01).abs() < 1e-9, "{} → {}", before[1].y, moved[1].y);
    in_editor(window, cx, |window, cx| window.press("delete", cx));
    assert_eq!(points(&rx).len(), 2);
}

/// Stored in a library, a curve is a preset the cue remembers; drawing on ends that, and a preset that changed since is
/// taken again only when the operator says so.
#[gpui_kit::test]
fn a_curve_is_stored_as_a_preset(cx: &mut TestAppContext) {
    use jq_show::{FadeCurve, FadeDomain, FadeShape};
    let libraries = crate::testing::libraries(cx);
    let (window, store, rx) = curve_harness(Some(libraries.clone()), cx);
    in_editor(window, cx, |window, cx| window.click("curve-store", cx));
    // The name field has the focus.
    in_editor(window, cx, |window, cx| {
        for letter in ["s", "l", "o", "w"] {
            window.press(letter, cx);
        }
    });
    in_editor(window, cx, |window, cx| window.click("curve-store-now", cx));
    let stored = curves(&rx).pop().expect("the cue takes the note").fade_in;
    let from = stored.preset.clone().expect("a note where it is from");
    assert_eq!((from.name.as_str(), stored.unnoted()), ("slow", FadeCurve::FADE_IN));
    assert_eq!(libraries.curves().len(), 1);
    in_editor(window, cx, |window, _| {
        assert!(window.try_find("curve-preset-0-0").is_some());
        assert!(window.try_find("curve-update").is_none(), "as in the library");
    });
    // Another machine's version of the library, or an edit there.
    let other = FadeCurve::new(FadeDomain::Fader, FadeShape::Linear);
    store.update(cx, |store, cx| {
        store.change_libraries(
            |libraries| libraries.save_curve(from.library, "slow", other.clone()).map(drop),
            cx,
        )
    });
    in_editor(window, cx, |_, _| {});
    assert!(curves(&rx).is_empty(), "nothing changes by itself");
    in_editor(window, cx, |window, cx| window.click("curve-update", cx));
    let updated = curves(&rx).pop().unwrap().fade_in;
    assert_eq!(updated.unnoted(), other);
    assert!(updated.preset.is_some());
    in_editor(window, cx, |window, cx| window.click(("curve-shape", 1usize), cx));
    assert_eq!(curves(&rx).pop().unwrap().fade_in.preset, None, "a curve of its own again");
}
