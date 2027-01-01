//! Timecode of sound cues and the fields of timecode cues.

use jq_backend::session::{CueProblem, Problem};
use jq_show::{FrameRate, OnPass, Repeat, SoundCue, SoundTimecode, TimecodeCue, TimecodeStart};

use super::*;
use crate::panels::inspector::tabs::notices_of;
use crate::testing::{click, found, type_into_field};

fn clock(number: &str, start: TimecodeStart, duration: Option<f64>) -> Cue {
    let mut cue = Cue::new(CueKind::Timecode(TimecodeCue { start, duration }));
    cue.number = number.into();
    cue
}

fn sending(number: &str, change: impl FnOnce(&mut SoundCue)) -> Cue {
    let mut cue = sound(number, "Rain", "main");
    let CueKind::Sound(sound) = &mut cue.kind else { unreachable!() };
    sound.timecode = Some(SoundTimecode::default());
    change(sound);
    cue
}

fn sounds(rx: &Receiver<Request>) -> Vec<Option<SoundTimecode>> {
    let sound = |cue: Cue| match cue.kind {
        CueKind::Sound(sound) => Some(sound.timecode),
        _ => None,
    };
    updated(rx).into_iter().filter_map(sound).collect()
}

fn clocks(rx: &Receiver<Request>) -> Vec<TimecodeCue> {
    let clock = |cue: Cue| match cue.kind {
        CueKind::Timecode(clock) => Some(clock),
        _ => None,
    };
    updated(rx).into_iter().filter_map(clock).collect()
}

fn toggle(window: WindowHandle<Inspector>, group: &str, at: usize, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.within(ElementId::Name(group.to_owned().into())).click(("toggle", at), cx);
    })
    .unwrap();
}

/// What the sending depends on is only there once the cue sends, and the choice for its passes only if it has some.
#[gpui_kit::test]
fn a_sound_cue_shows_what_its_timecode_needs(cx: &mut TestAppContext) {
    let looped = sending("3", |sound| sound.loop_mode = Repeat::Times(3));
    let open = sending("4", |sound| {
        sound.loop_mode = Repeat::Forever;
        sound.timecode.as_mut().unwrap().on_pass = OnPass::RunOn;
    });
    let cues = vec![sound("1", "Rain", "main"), sending("2", |_| {}), looped, open];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, rx) = harness(cues, |_| {}, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    for (at, start, passes) in [(0, false, false), (1, true, false), (2, true, true), (3, true, true)] {
        select(&store, &ids[at..=at], cx);
        assert_eq!(found(window, row(t!("timecode.start")), cx), start, "cue {}", at + 1);
        assert_eq!(found(window, row(t!("timecode.on_pass")), cx), passes, "cue {}", at + 1);
    }
    select(&store, &ids[..1], cx);
    click(window, "switch-timecode", cx);
    assert_eq!(sounds(&rx), [Some(SoundTimecode::default())]);
    select(&store, &ids[2..3], cx);
    toggle(window, "toggle-timecode-pass", 1, cx);
    let sent = sounds(&rx);
    assert_eq!(sent.iter().map(|timecode| timecode.unwrap().on_pass).collect::<Vec<_>>(), [OnPass::RunOn]);
}

/// An address is taken as it is usually typed and counted at the show's rate; what is none is put back.
#[gpui_kit::test]
fn an_address_is_typed(cx: &mut TestAppContext) {
    let cue = sending("1", |_| {});
    let id = cue.id;
    let (window, store, rx) = harness(vec![cue], |view| view.show.timecode_rate = FrameRate::F29_97Drop, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    select(&store, &[id], cx);
    for (typed, start) in
        [("2:30", Some("02:30:00:00")), ("10:01:00:00", Some("10:01:00:02")), ("noon", None), ("25:00", None)]
    {
        type_into_field(window, &t!("timecode.start"), typed, cx);
        blur(window, cx);
        let sent: Vec<String> =
            sounds(&rx).iter().map(|timecode| timecode.unwrap().start.to_string()).collect();
        assert_eq!(sent, start.into_iter().collect::<Vec<_>>(), "{typed}");
    }
}

#[gpui_kit::test]
fn a_timecode_cue_begins_at_an_address_or_sends_the_time(cx: &mut TestAppContext) {
    let at = TimecodeStart::At("10:00:00:00".parse().unwrap());
    let cues = vec![clock("1", at, None), clock("2", TimecodeStart::TimeOfDay, Some(5.0))];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, rx) = harness(cues, |_| {}, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    select(&store, &ids[..1], cx);
    // Nothing of a sound.
    assert!(!found(window, "inspector-tab-sound", cx) && !found(window, "inspector-tab-effects", cx));
    assert!(found(window, "inspector-tab-trigger", cx) && !found(window, "select-bus", cx));
    toggle(window, "toggle-timecode-from", 1, cx);
    assert_eq!(clocks(&rx), [TimecodeCue { start: TimecodeStart::TimeOfDay, duration: None }]);
    select(&store, &ids[1..], cx);
    toggle(window, "toggle-timecode-from", 0, cx);
    assert_eq!(clocks(&rx), [TimecodeCue { start: TimecodeStart::default(), duration: Some(5.0) }]);
    toggle(window, "timecode-duration", 0, cx);
    assert_eq!(clocks(&rx).last().map(|clock| clock.duration), Some(None));
    // Both: none of what differs is changed.
    select(&store, &ids, cx);
    toggle(window, "timecode-duration", 1, cx);
    let sent = edits(&rx);
    let [EditOp::UpdateCues { cues }] = sent.as_slice() else { panic!("one edit of both: {sent:?}") };
    let secs = |cue: &Cue| match &cue.kind {
        CueKind::Timecode(clock) => clock.duration,
        _ => None,
    };
    assert!(
        cues.iter().all(|cue| secs(cue).is_some()) && cues.iter().any(|cue| secs(cue) == Some(5.0)),
        "{cues:?}"
    );
}

/// The problems of its timecode lead to its fields.
#[test]
fn a_problem_leads_to_the_timecode() {
    let cue = clock("1", TimecodeStart::default(), None);
    let output = Problem::Cue(CueProblem::TimecodeOutput { channel: None });
    let info = crate::model::CueInfo { problems: vec![output], ..Default::default() };
    let notices = notices_of(&cue, Some(&info), 0.0);
    assert_eq!(notices.len(), 1);
    assert_eq!((notices[0].tab, notices[0].field), (Some(InspectorTab::Main), Some("timecode")));
}

/// A timecode cue has a second trigger, but no file to keep loaded; nor do several cues with one among them.
#[gpui_kit::test]
fn only_what_sounds_is_kept_loaded(cx: &mut TestAppContext) {
    let cues = vec![clock("1", TimecodeStart::default(), None), sound("2", "Rain", "main")];
    let ids: Vec<CueId> = cues.iter().map(|cue| cue.id).collect();
    let (window, store, _rx) = harness(cues, |_| {}, cx);
    cx.simulate_window_resize(window.into(), size(px(900.0), px(1600.0)));
    for (chosen, kept) in [(&ids[1..], true), (&ids[..1], false), (&ids[..], false)] {
        select(&store, chosen, cx);
        click(window, "inspector-tab-trigger", cx);
        assert!(found(window, "select-second-trigger", cx));
        assert_eq!(found(window, "switch-keep-loaded", cx), kept, "{} cues", chosen.len());
    }
}
