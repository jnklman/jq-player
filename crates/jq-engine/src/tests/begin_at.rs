//! Voices that begin at a given frame of the output, within a block or a callback.

use super::*;

/// Voices of all kinds.
fn kinds() -> Vec<(&'static str, VoiceParams)> {
    let plain = || VoiceParams {
        out: VoiceOut::Busses(Sends::to(0, 0.7)),
        fade_in_frames: 700,
        end_blend_frames: 480,
        ..VoiceParams::new(sine_buffer(700.0, 0.2))
    };
    let effect = |id, settings: EffectSettings| EffectParams { id: EffectId(id), on: true, settings };
    let delay = EffectKind::Delay { time: 0.01, feedback: 0.4, high_cut: 5000.0, ping_pong: true };
    let bell = Some(Band { shape: BandShape::Bell, freq: 700.0, gain_db: 6.0, q: 1.0 });
    let mut bands = [None; MAX_BANDS];
    bands[0] = bell;
    let effects = vec![effect(0, EffectKind::Eq(bands).into()), effect(1, delay.mixed(1.0, 0.5))];
    vec![
        ("plain", plain()),
        ("looped", VoiceParams { loops: [delayed(1000, 3000, Some(1), 300)].into(), ..plain() }),
        ("fast", VoiceParams { rate: 1.3, pitch: 1.3, ..plain() }),
        ("stretched", VoiceParams { rate: 1.1, pitch: 0.9, ..plain() }),
        ("with effects", VoiceParams { effects, ..plain() }),
        ("ducked", VoiceParams { obeys: 1, feeds: 2, ..plain() }),
        ("direct", VoiceParams { out: VoiceOut::Direct(0), ..plain() }),
    ]
}

/// What is heard of a voice in callbacks of these lengths, over and over; `play` is done before the callback that begins
/// at the frame given, if one does.
fn heard(p: &VoiceParams, lengths: &[usize], play: usize) -> Vec<f32> {
    let (mut ctl, mut mix) = setup_hz(1);
    ctl.set_matrix(Matrix::new(Matrix::pair(0, 0)));
    let (mut at, mut out) = (0, Vec::new());
    for length in lengths.iter().cycle() {
        if at == play {
            ctl.play(p.clone()).unwrap();
        }
        if at >= 20_000 {
            break;
        }
        let mut callback = vec![0.0; length * 2];
        mix.process(&mut callback);
        ctl.poll_events().for_each(drop);
        out.extend(callback);
        at += length;
    }
    out.truncate(20_000 * 2);
    out
}

/// It sounds bit for bit as one that is started before a callback that begins there (but for effects, which reckon in
/// blocks and so round otherwise).
#[test]
fn a_voice_begins_exactly_at_its_frame() {
    for (kind, p) in kinds() {
        for begin in [1, 255, 256, 700, 1023, 1024, 4000] {
            let started = heard(&p, &[begin], begin);
            // (The stretcher needs some callbacks first, or the other one would begin late.)
            let begin = if kind == "stretched" { begin + 9000 } else { begin };
            let waits = VoiceParams { begin_at: Some(begin as u64), ..p.clone() };
            for lengths in [&[1024][..], &[256], &[64], &[100, 7, 480], &[4096]] {
                let out = heard(&waits, lengths, 0);
                let first = out.iter().position(|sample| *sample != 0.0).unwrap() / 2;
                assert!(first >= begin && first < begin + 3, "{kind} at {begin}: {first}");
                assert!(out[..begin * 2].iter().all(|sample| *sample == 0.0));
                if kind != "stretched" {
                    let most = if kind == "with effects" { 1e-6 } else { 0.0 };
                    let same = out.iter().zip(&started).all(|(a, b)| (a - b).abs() <= most);
                    assert!(same, "{kind} at {begin}, {lengths:?}");
                }
            }
        }
    }
}

#[test]
fn a_frame_that_has_gone_by_is_at_once() {
    let (mut ctl, mut mix) = setup(2);
    left(&mut mix, 100);
    for begin in [0, 99, 100] {
        let id =
            ctl.play(VoiceParams { begin_at: Some(begin), ..VoiceParams::new(ramp_buffer(900)) }).unwrap();
        assert_eq!(played_frames(&mut mix, 3), [0, 1, 2]);
        ctl.stop(id).unwrap();
        left(&mut mix, 50);
    }
}

/// A voice that begins at 150, after 100 frames.
fn waiting(edit: impl FnOnce(&mut VoiceParams)) -> (Controller, Mixer, VoiceId) {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams { begin_at: Some(150), ..VoiceParams::new(ramp_buffer(900)) };
    edit(&mut p);
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 100), [0; 100]);
    assert!(!ctl.poll_events().any(|e| matches!(e, Event::Started(_) | Event::NearEnd(_))));
    (ctl, mix, id)
}

#[test]
fn it_is_told_as_started_when_it_begins() {
    let (mut ctl, mut mix, id) = waiting(|p| p.notify_before_end = Some(2000));
    left(&mut mix, 50);
    assert!(!ctl.poll_events().any(|e| matches!(e, Event::Started(_) | Event::NearEnd(_))));
    left(&mut mix, 1);
    let events: Vec<Event> = ctl.poll_events().collect();
    assert!(matches!(events[..], [Event::Started(a), Event::NearEnd(b), ..] if a == id && b == id));
}

#[test]
fn a_stop_ends_a_voice_that_waits() {
    type Stop<'a> = &'a dyn Fn(&mut Controller, VoiceId);
    let second = Duration::from_secs(1);
    let stops: [Stop; 4] = [
        &|ctl, id| ctl.stop(id).unwrap(),
        &|ctl, id| ctl.fade_out(id, second, Curve::LINEAR).unwrap(),
        &|ctl, _| ctl.stop_all().unwrap(),
        &|ctl, _| ctl.fade_all(second, Curve::LINEAR).unwrap(),
    ];
    for stop in stops {
        let (mut ctl, mut mix, id) = waiting(|_| ());
        stop(&mut ctl, id);
        assert_eq!(played_frames(&mut mix, 10), [0; 10]);
        assert_eq!(finished(&mut ctl), [id]);
    }
}

#[test]
fn a_pause_does_not_put_the_frame_off() {
    // Resumed in time it begins there, at full level.
    let (mut ctl, mut mix, id) = waiting(|p| p.start = 500);
    ctl.pause(id).unwrap();
    left(&mut mix, 20);
    ctl.resume(id).unwrap();
    let heard = played_frames(&mut mix, 60);
    assert_eq!(heard[..30], [0; 30]);
    assert_eq!(heard[30..], (500..530).collect::<Vec<_>>());
    // Later, it begins with the resume, blending in.
    let (mut ctl, mut mix, id) = waiting(|p| p.start = 500);
    ctl.pause(id).unwrap();
    assert_eq!(played_frames(&mut mix, 200), [0; 200]);
    ctl.resume(id).unwrap();
    let heard = played_frames(&mut mix, 20);
    assert!(heard[1] < 200 && heard[10..] == (510..520).collect::<Vec<_>>(), "{heard:?}");
}

#[test]
fn a_seek_moves_where_a_waiting_voice_begins() {
    let (mut ctl, mut mix, id) = waiting(|p| p.loop_crossfade_frames = 10);
    ctl.seek(id, 300, 20).unwrap();
    let heard = played_frames(&mut mix, 60);
    assert_eq!(heard[..50], [0; 50]);
    assert_eq!(heard[50..], (300..310).collect::<Vec<_>>());
}

/// Moves begin with the voice, and its triggers count from its frame.
#[test]
fn fades_and_triggers_begin_with_the_voice() {
    let (mut ctl, mut mix, id) = waiting(|p| p.buffer = constant_buffer(900, 1.0));
    ctl.ramp(id, 0.0, Duration::from_millis(100), Curve::LINEAR, false).unwrap();
    let heard = left(&mut mix, 100);
    assert!(all_close(&heard[..50], |_| 0.0));
    assert!(heard[50] > 0.98 && (heard[99] - 0.5).abs() < 0.02, "{} {}", heard[50], heard[99]);

    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams { begin_at: Some(150), ..VoiceParams::new(ramp_buffer(900)) };
    p.triggers = [Trigger::new(0), Trigger::new(20)].into();
    ctl.play(p).unwrap();
    let mut told = Vec::new();
    for callback in 0..20 {
        left(&mut mix, 10);
        told.extend(ctl.poll_events().filter_map(|e| match e {
            Event::TriggerAhead { index, at, .. } => Some((callback, index, at)),
            _ => None,
        }));
    }
    assert_eq!(told, [(13, 0, 150), (15, 1, 170)]);
}

#[test]
fn a_frame_that_never_comes_does_no_harm() {
    let (mut ctl, mut mix) = setup(2);
    let mut p = VoiceParams { begin_at: Some(u64::MAX), ..VoiceParams::new(ramp_buffer(900)) };
    p.triggers = vec![Trigger::new(0), Trigger::new(100)];
    let id = ctl.play(p).unwrap();
    assert_eq!(played_frames(&mut mix, 2000), [0; 2000]);
    assert!(!ctl.poll_events().any(|e| matches!(e, Event::TriggerAhead { .. } | Event::Started(_))));
    ctl.stop(id).unwrap();
    left(&mut mix, 1);
    assert_eq!(finished(&mut ctl), [id]);
}

/// The file is loaded meanwhile; if it is not there in time, the voice begins as soon as it is.
#[test]
fn a_waiting_voice_waits_for_its_data_as_well() {
    for (loaded_at, begins) in [(100, 150), (200, 200), (400, 250)] {
        let (buffer, data) = stream_buffer(2, &[]);
        let (mut ctl, mut mix) = setup(2);
        let p = VoiceParams { begin_at: Some(150), wait_frames: 100, start: 10, ..VoiceParams::new(buffer) };
        ctl.play(p).unwrap();
        let mut started = None;
        for callback in 0..60 {
            if callback * 10 == loaded_at {
                data.store(0, vec![0.5; stream::CHUNK_FRAMES * 2]);
            }
            left(&mut mix, 10);
            if ctl.poll_events().any(|e| matches!(e, Event::Started(_))) {
                started = started.or(Some(callback * 10));
            }
        }
        assert_eq!(started, Some(begins), "loaded at {loaded_at}");
    }
}
