use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::{Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Window, div, point, px};

use super::drag::Press;
use super::lanes::Lanes;
use super::paint::{columns, first_column};
use super::*;
use jq_show::Mark;

use crate::waveform::parts::{self as part_edit, passes};
use crate::waveform::peaks::{Load, Peaks, Tiles};
use crate::waveform::selection::Selection;
use crate::waveform::{Edge, Handle, Stretch, Times};

/// Scrolled by any fraction of a pixel, the columns only move: each keeps its height.
#[test]
fn scrolling_moves_the_columns_without_changing_them() {
    // Uneven peaks, between one and two of them a column.
    let peaks = (0..8000u32).map(|i| (i * 7919 % 101) as f32 / 100.0).collect();
    let overview = Stretch { from: 0.0, to: 40.0, peaks };
    let tiles = Tiles::default();
    for scale in [1.0, 1.25, 1.5, 1.75] {
        let per_sec = 73.3 * f64::from(scale);
        let whole = columns(&overview, &tiles, None, per_sec, 0, 2000);
        for step in 0..200 {
            let first = first_column(step as f32 * 0.37, scale);
            let view = columns(&overview, &tiles, None, per_sec, first, 500);
            assert_eq!(view, whole[first as usize..][..500], "scale {scale}, step {step}");
        }
    }
}

/// The timeline with lanes as wide as its second field says.
struct Host(gpui_kit::Entity<Timeline>, Pixels);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().w(self.1 + px(GUTTER + 2.0)).h(px(200.0)).child(self.0.clone())
    }
}

fn shown(locked: bool) -> Shown {
    Shown {
        media_dir: PathBuf::new(),
        file: "a.wav".into(),
        version: 0,
        file_duration: Some(100.0),
        times: Times {
            reversed: false,
            parts: Vec::new(),
            start: 0.0,
            end: None,
            vamps: Vec::new(),
            marks: Vec::new(),
            fade_in: 0.0,
            fade_out: 0.0,
            end_fade: false,
            curves: jq_show::FadeCurves::both(jq_show::FadeCurve::LINEAR),
        },
        locked,
        jumps: true,
        triggers: TriggerLooks::default(),
        audible: true,
        previewing: false,
        playhead: None,
        floor_db: -60.0,
        timecode: None,
    }
}

/// Laid out with another width, the timeline draws once more with it and keeps the time at its left edge.
#[gpui_kit::test]
fn a_resize_keeps_the_time_at_the_left_edge(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    let window = cx.add_window(|_, cx| Host(cx.new(Timeline::new), px(400.0)));
    let frame = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    };
    let state = |cx: &mut gpui_kit::TestAppContext| {
        window
            .read_with(cx, |host, cx| {
                let timeline = host.0.read(cx);
                (timeline.width, timeline.view_width(), timeline.scroll_left / timeline.content_width())
            })
            .unwrap()
    };
    frame(cx);
    window
        .update(cx, |host, _, cx| {
            host.0.update(cx, |timeline, cx| {
                timeline.zoom = 4.0;
                timeline.set_scroll(timeline.scroll_range(), cx);
            });
        })
        .unwrap();
    frame(cx);
    assert_eq!(state(cx).2, 0.75);
    for width in [200.0, 600.0] {
        window.update(cx, |host, _, _| host.1 = px(width)).unwrap();
        frame(cx);
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
        let (drawn, laid_out, left) = state(cx);
        assert_eq!(drawn, laid_out, "drawn again with the new width");
        assert!((left - 0.75).abs() < 1e-3, "{width}: {left}");
    }
}

/// Zoomed in, the scrollbar shows, and its keys scroll.
#[gpui_kit::test]
fn the_scrollbar_shows_zoomed_in_and_takes_keys(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let (window, timeline) = with_parts(cx, &[]);
    let frame = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.try_find("timeline-scrollbar").is_some()
        })
        .unwrap()
    };
    assert!(!frame(cx), "the whole cue is in view");
    timeline.update(cx, |timeline, cx| {
        timeline.zoom = 4.0;
        cx.notify();
    });
    assert!(frame(cx));
    window.update(cx, |_, window, cx| window.focus(&timeline.read(cx).scrollbar.clone(), cx)).unwrap();
    frame(cx);
    cx.update_window(window.into(), |_, window, cx| window.press("right", cx)).unwrap();
    assert_eq!(timeline.read_with(cx, |timeline, _| timeline.scroll_left), 40.0);
}

/// The first part's start and the last part's end, which lie on the cue's ends, drag outward too: as far as the
/// file goes.
#[gpui_kit::test]
fn the_outer_edges_drag_outward(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_two_parts(cx);
    let mut drag = |part: usize, edge: Edge, x: f32| {
        cx.update_window(window.into(), |_, window, cx| {
            timeline.update(cx, |timeline, cx| {
                timeline.grab_edge(part, edge, cx);
                move_to(timeline, x, window, cx);
                timeline.dragged().unwrap().parts[part].range(100.0).unwrap()
            })
        })
        .unwrap()
    };
    assert_eq!(drag(1, Edge::End, 2000.0), (50.0, 100.0));
    assert_eq!(drag(0, Edge::Start, -2000.0), (0.0, 40.0));
}

/// A timeline 400 px wide with parts 10–40 s and 50–90 s of a 100 s file, drawn once.
fn with_two_parts(
    cx: &mut gpui_kit::TestAppContext,
) -> (gpui_kit::WindowHandle<Host>, gpui_kit::Entity<Timeline>) {
    with_parts(cx, &[(10.0, 40.0), (50.0, 90.0)])
}

/// A timeline 400 px wide with parts (from, to) of a 100 s file, drawn once.
fn with_parts(
    cx: &mut gpui_kit::TestAppContext,
    parts: &[(f64, f64)],
) -> (gpui_kit::WindowHandle<Host>, gpui_kit::Entity<Timeline>) {
    use gpui_kit::test::TestWindowExt;
    crate::theme::init_test(cx);
    let window = cx.add_window(|_, cx| Host(cx.new(Timeline::new), px(400.0)));
    let timeline = window.read_with(cx, |host, _| host.0.clone()).unwrap();
    let mut with_parts = shown(false);
    with_parts.times.parts = parts.iter().map(|&(from, to)| jq_show::Part::file(from, to)).collect();
    timeline.update(cx, |timeline, cx| {
        timeline.show(with_parts, cx);
        let peaks = Stretch { from: 0.0, to: 100.0, peaks: vec![0.5; 8000] };
        let file = timeline.shown.clone().unwrap().file;
        Peaks::put(Path::new(""), &file, 0, timeline.buckets, Load::Ready(Arc::new(peaks)), cx);
    });
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx)).unwrap();
    (window, timeline)
}

/// Moves the pressed pointer to `x` (in the view), without snapping.
fn move_to(timeline: &mut Timeline, x: f32, window: &mut Window, cx: &mut Context<Timeline>) {
    let e = MouseMoveEvent {
        position: point(timeline.view.get().origin.x + px(x), px(100.0)),
        pressed_button: Some(MouseButton::Left),
        modifiers: gpui_kit::Modifiers { alt: true, ..gpui_kit::Modifiers::default() },
    };
    timeline.pointer_moved(&e, window, cx);
}

/// Where the dragged edge is in the view.
fn trim_edge_x(timeline: &Timeline) -> f32 {
    let Some(Press::Trim(trim)) = &timeline.press else { panic!("no edge dragged") };
    trim.edge_x(100.0).unwrap()
}

/// Held past a side of the view, a part's edge scrolls the view and goes along, under the pointer; let go, the
/// view that had the whole cue has it again.
#[gpui_kit::test]
fn a_dragged_edge_scrolls_the_view(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_two_parts(cx);
    let t0 = Instant::now();
    let step = std::time::Duration::from_millis(50);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            // The last part's end, past the right side.
            timeline.grab_edge(1, Edge::End, cx);
            move_to(timeline, 410.0, window, cx);
            let end = |timeline: &Timeline| timeline.dragged().unwrap().parts[1].range(100.0).unwrap().1;
            let before = end(timeline);
            for i in 0..3 {
                timeline.scroll_drag(t0 + step * i, cx);
            }
            assert!(end(timeline) > before + 5.0, "{before} → {}", end(timeline));
            assert!(
                (trim_edge_x(timeline) - 410.0).abs() < 0.5,
                "under the pointer: {}",
                trim_edge_x(timeline)
            );
            timeline.release(window, cx);
            assert_eq!(timeline.zoom, 1.0);
            assert_eq!(timeline.scroll_left, 0.0);

            // The first part's start, past the left side.
            timeline.grab_edge(0, Edge::Start, cx);
            move_to(timeline, -10.0, window, cx);
            let start = |timeline: &Timeline| timeline.dragged().unwrap().parts[0].range(100.0).unwrap().0;
            let before = start(timeline);
            for i in 0..2 {
                timeline.scroll_drag(t0 + step * i, cx);
            }
            assert!(start(timeline) < before - 3.0, "{before} → {}", start(timeline));
            assert!(
                (trim_edge_x(timeline) + 10.0).abs() < 0.5,
                "under the pointer: {}",
                trim_edge_x(timeline)
            );

            // Back inside the view, it stops.
            move_to(timeline, 200.0, window, cx);
            let scroll = timeline.scroll_left;
            timeline.scroll_drag(t0 + step * 4, cx);
            timeline.scroll_drag(t0 + step * 5, cx);
            assert_eq!(timeline.scroll_left, scroll);
        });
    })
    .unwrap();
}

/// Far past the side the view goes on scrolling; once the edge ends at the file, it stops with the edge at the
/// side, not past it.
#[gpui_kit::test]
fn the_scrolling_ends_with_the_file(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_parts(cx, &[(10.0, 40.0), (50.0, 60.0)]);
    let t0 = Instant::now();
    let step = std::time::Duration::from_millis(50);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            // Zoomed in, so the view keeps its place when let go.
            timeline.set_zoom(2.0, None, cx);
            timeline.grab_edge(1, Edge::End, cx);
            move_to(timeline, 600.0, window, cx);
            let end = |timeline: &Timeline| timeline.dragged().unwrap().parts[1].range(100.0).unwrap().1;
            let before = end(timeline);
            assert!(timeline.scroll_drag(t0, cx));
            assert!(timeline.scroll_drag(t0 + step, cx));
            assert!(end(timeline) > before, "goes on far past the side");
            let mut i = 2;
            while timeline.scroll_drag(t0 + step * i, cx) {
                i += 1;
                assert!(i < 100, "never stops");
            }
            assert_eq!(end(timeline), 100.0);
            let width = timeline.view_width();
            assert!((trim_edge_x(timeline) - width).abs() < 0.5, "at the side: {}", trim_edge_x(timeline));
            assert!((timeline.scroll_left - timeline.scroll_range()).abs() < 0.5, "no gap");
            // Let go, the view stays where it is.
            let scroll = timeline.scroll_left;
            timeline.release(window, cx);
            assert!((timeline.scroll_left - scroll).abs() < 0.5);
        });
    })
    .unwrap();
}

/// Zoomed in, a handle held past a side scrolls the view and follows the pointer, up to the end of the time line;
/// one that cannot follow (the start, held at the end) stops it.
#[gpui_kit::test]
fn a_dragged_handle_scrolls_the_view(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_parts(cx, &[]);
    let t0 = Instant::now();
    let step = std::time::Duration::from_millis(50);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            timeline.set_zoom(4.0, None, cx);
            timeline.set_scroll(0.0, cx);
            let mut times = timeline.shown.as_ref().unwrap().times.clone();
            times.end = Some(10.0);
            timeline.shown.as_mut().unwrap().times = times;
            timeline.grab(Handle::End, cx);
            move_to(timeline, 450.0, window, cx);
            let end = |timeline: &Timeline| timeline.dragged().unwrap().end.unwrap_or(100.0);
            let before = end(timeline);
            assert!(timeline.scroll_drag(t0, cx));
            assert!(timeline.scroll_drag(t0 + step, cx));
            assert!(timeline.scroll_left > 0.0);
            assert!(end(timeline) > before, "{before} → {}", end(timeline));
            let mut i = 2;
            while timeline.scroll_drag(t0 + step * i, cx) {
                i += 1;
                assert!(i < 200, "never stops");
            }
            assert_eq!(timeline.scroll_left, timeline.scroll_range());
            assert_eq!(end(timeline), 100.0);
            timeline.release(window, cx);

            // The start cannot pass the end: held past the right side, it stops the view.
            let mut times = timeline.shown.as_ref().unwrap().times.clone();
            times.end = Some(30.0);
            timeline.shown.as_mut().unwrap().times = times;
            timeline.set_scroll(0.0, cx);
            timeline.grab(Handle::Start, cx);
            move_to(timeline, 450.0, window, cx);
            let mut i = 0;
            while timeline.scroll_drag(t0 + step * i, cx) {
                i += 1;
                assert!(i < 200, "never stops");
            }
            let start = timeline.dragged().unwrap().start;
            assert!(start < 30.0 && start > 29.0, "{start}");
            assert!(timeline.scroll_left < timeline.scroll_range());
        });
    })
    .unwrap();
}

/// Zoomed in, a trimmed part leaves the view at its scale.
#[gpui_kit::test]
fn a_trim_keeps_the_scale(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_two_parts(cx);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            timeline.set_zoom(2.0, None, cx);
            let pps = timeline.px_per_sec(cx);
            timeline.grab_edge(0, Edge::End, cx);
            move_to(timeline, 100.0, window, cx);
            timeline.release(window, cx);
            assert!(timeline.zoom > 1.0 && timeline.zoom < 2.0, "{}", timeline.zoom);
            assert!((timeline.px_per_sec(cx) - pps).abs() < 1e-6);
        });
    })
    .unwrap();
}

/// Locked or given another file in the middle of a drag, the handle is let go and nothing is sent.
#[gpui_kit::test]
fn a_lock_ends_a_handles_drag(cx: &mut gpui_kit::TestAppContext) {
    crate::theme::init_test(cx);
    let timeline = cx.new(Timeline::new);
    for next in [shown(true), Shown { file: "b.wav".into(), ..shown(false) }] {
        timeline.update(cx, |timeline, cx| {
            timeline.show(shown(false), cx);
            timeline.grab(Handle::Start, cx);
            timeline.show(shown(false), cx);
            assert!(timeline.dragged().is_some(), "the drag goes on");
            timeline.show(next, cx);
            assert!(timeline.dragged().is_none());
        });
    }
}

/// Presses the waveform at `from` (view x).
fn press_wave(timeline: &mut Timeline, from: f32, clicks: usize, cx: &mut Context<Timeline>) {
    let origin = timeline.view.get().origin;
    let y = timeline.wave_top() + timeline.wave_height() / 2.0;
    let e = MouseDownEvent {
        position: origin + point(px(from), px(y)),
        click_count: clicks,
        ..MouseDownEvent::default()
    };
    timeline.press_area(&e, cx);
}

/// A click on the waveform sets the cursor; a drag selects a section, whose edges snap unless Alt is held; the
/// ruler moves the cursor and leaves the section.
#[gpui_kit::test]
fn a_drag_across_the_waveform_selects_a_section(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_parts(cx, &[]);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            // 4 px a second.
            timeline.shown.as_mut().unwrap().times.marks = Mark::jumps([20.0]);
            press_wave(timeline, 200.0, 1, cx);
            timeline.release(window, cx);
            assert_eq!((timeline.cursor(), timeline.selection()), (Some(50.0), Selection::Cursor));

            press_wave(timeline, 200.0, 1, cx);
            move_to(timeline, 202.0, window, cx);
            assert_eq!(timeline.selection(), Selection::Cursor, "not yet a drag");
            move_to(timeline, 84.0, window, cx);
            assert_eq!(timeline.selection(), Selection::Section { from: 21.0, to: 50.0 }, "Alt: freely");
            let e = MouseMoveEvent {
                position: point(timeline.view.get().origin.x + px(84.0), px(100.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: gpui_kit::Modifiers::default(),
            };
            timeline.pointer_moved(&e, window, cx);
            assert_eq!(timeline.selection(), Selection::Section { from: 20.0, to: 50.0 }, "to the mark");
            timeline.release(window, cx);
            assert_eq!(timeline.cursor(), Some(50.0), "the cursor stays");

            // An edge over the other one.
            timeline.grab_section(Edge::Start, cx);
            move_to(timeline, 240.0, window, cx);
            timeline.release(window, cx);
            assert_eq!(timeline.selection(), Selection::Section { from: 50.0, to: 60.0 });

            let origin = timeline.view.get().origin;
            let on_ruler = MouseDownEvent {
                position: origin + point(px(40.0), px(10.0)),
                click_count: 1,
                ..MouseDownEvent::default()
            };
            timeline.press_area(&on_ruler, cx);
            timeline.release(window, cx);
            assert_eq!(timeline.cursor(), Some(10.0));
            assert_eq!(timeline.selection(), Selection::Section { from: 50.0, to: 60.0 });

            timeline.zoom_to_selection(cx);
            assert!((timeline.zoom() - 100.0 / 13.0).abs() < 1e-6, "{}", timeline.zoom());
            assert!((timeline.scroll_left / timeline.content_width() - 0.485).abs() < 1e-3);
        });
    })
    .unwrap();
}

/// A double-click sets a mark and selects it; another one there removes it.
#[gpui_kit::test]
fn a_double_click_sets_a_mark_and_selects_it(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_parts(cx, &[]);
    cx.update_window(window.into(), |_, _, cx| {
        timeline.update(cx, |timeline, cx| {
            timeline.shown.as_mut().unwrap().times.marks = Mark::jumps([80.0]);
            press_wave(timeline, 200.0, 2, cx);
            assert_eq!(timeline.shown.as_ref().unwrap().times.marks, Mark::jumps([50.0, 80.0]));
            assert_eq!(timeline.selection(), Selection::Mark(0));
            press_wave(timeline, 201.0, 2, cx);
            assert_eq!(timeline.shown.as_ref().unwrap().times.marks, Mark::jumps([80.0]));
            assert_eq!(timeline.selection(), Selection::Cursor);
        });
    })
    .unwrap();
}

/// A trigger is dragged past a mark and stays selected; a double-click on it sets no mark. The label of what it starts is
/// left out where there is no room.
#[gpui_kit::test]
fn a_trigger_is_dragged_in_the_lane_of_the_marks(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt;
    let (window, timeline) = with_parts(cx, &[]);
    let cue = jq_show::Cue::new(jq_show::CueKind::Wait(jq_show::WaitCue { duration: 1.0 }));
    let trigger = Mark::trigger(25.0, Some(jq_show::CueStart::Link(cue.id)));
    let show = jq_show::Show { cues: vec![cue], ..jq_show::Show::default() };
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            let shown = timeline.shown.as_mut().unwrap();
            shown.times.marks = vec![trigger.clone(), Mark::jump(50.0)];
            shown.triggers = TriggerLooks::of(&show, &shown.times.marks);
            cx.notify();
        });
        window.render_frame(cx);
        let id = ("timeline-trigger", 0usize);
        let name = format!(
            "{} · {}",
            t!("wave.trigger_at", time = crate::format::position(25.0)),
            t!("cue.quoted", title = t!("cue.untitled"))
        );
        assert_eq!(window.find(id).label(), Some(name.as_str()));
        window.double_click(id, cx);
        window.render_frame(cx);
        assert_eq!(timeline.read(cx).shown.as_ref().unwrap().times.marks.len(), 2);
        assert_eq!(timeline.read(cx).selection(), Selection::Mark(0));
        let from = window.find(id).bounds().center();
        window.drag(from, point(from.x + px(200.0), from.y), cx);
        window.render_frame(cx);
        let timeline = timeline.read(cx);
        let marks = &timeline.shown.as_ref().unwrap().times.marks;
        assert!((marks[1].at - 75.0).abs() < 0.3 && !marks[1].is_jump(), "{marks:?}");
        assert_eq!(timeline.selection(), Selection::Mark(1));
    })
    .unwrap();
}

/// A vamp dragged past another stays selected; its edge snaps to a mark.
#[gpui_kit::test]
fn a_dragged_vamp_stays_selected(cx: &mut gpui_kit::TestAppContext) {
    let (window, timeline) = with_parts(cx, &[]);
    cx.update_window(window.into(), |_, window, cx| {
        timeline.update(cx, |timeline, cx| {
            let vamp = |start: f64, end: f64| jq_show::Vamp { start, end };
            let times = &mut timeline.shown.as_mut().unwrap().times;
            times.vamps = vec![vamp(20.0, 30.0), vamp(40.0, 50.0)];
            times.marks = Mark::jumps([10.0]);
            timeline.grab(Handle::VampStart(1), cx);
            assert_eq!(timeline.selection(), Selection::Vamp(1));
            let e = MouseMoveEvent {
                position: point(timeline.view.get().origin.x + px(43.0), px(100.0)),
                pressed_button: Some(MouseButton::Left),
                modifiers: gpui_kit::Modifiers::default(),
            };
            timeline.pointer_moved(&e, window, cx);
            timeline.release(window, cx);
            let vamps = &timeline.shown.as_ref().unwrap().times.vamps;
            assert_eq!(*vamps, [vamp(10.0, 50.0), vamp(20.0, 30.0)]);
            assert_eq!(timeline.selection(), Selection::Vamp(0));
        });
    })
    .unwrap();
}

/// The level line runs through the whole cue once one part has a level or one is selected; the selected part's
/// reaches over the level fades at its sides, not over a jump.
#[gpui_kit::test]
fn the_level_line_shows_the_level_fades(cx: &mut gpui_kit::TestAppContext) {
    let (_, timeline) = with_parts(cx, &[(0.0, 40.0), (40.0, 60.0), (80.0, 100.0)]);
    timeline.update(cx, |timeline, cx| {
        let lines = |timeline: &Timeline| {
            let times = timeline.shown.as_ref().unwrap().times.clone();
            let resolved = part_edit::sound_of(&times).resolve(100.0);
            let spans = passes(&times.parts, 100.0);
            let lanes = Lanes {
                times: &times,
                spans: &spans,
                resolved: &resolved,
                file_duration: 100.0,
                end: 80.0,
                locked: false,
                pps: 5.0,
                content: 400.0,
                left: 0.0,
                width: 400.0,
                backwards: false,
            };
            timeline.level_lines(&lanes)
        };
        assert!(lines(timeline).is_empty(), "all at 0 dB");
        timeline.select(Selection::Part(1), cx);
        assert_eq!(lines(timeline).len(), 4);
        let part = &mut timeline.shown.as_mut().unwrap().times.parts[1];
        *part = part.gain(-12.0).fade(Some(4.0), Some(4.0));
        let all = lines(timeline);
        let own = &all[3];
        assert_eq!((own.width, own.opacity), (2.5, 1.0));
        assert_eq!(own.points[0].0, 180.0, "from the beginning of the fade");
        assert!((own.points.last().unwrap().0 - 300.0).abs() < 0.1, "to the jump");
        timeline.select(Selection::Cursor, cx);
        assert_eq!(lines(timeline).len(), 3, "still there without a selection");
    });
}
