//! Meters. A report every 10 frames unless said otherwise.

use super::*;

/// The peaks reported among the pending events.
fn peaks(ctl: &mut Controller) -> Vec<(usize, f32, f32)> {
    ctl.poll_events()
        .filter_map(|e| match e {
            Event::BusPeak { slot, left, right } => Some((slot, left, right)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_bus_reports_its_peak_behind_fader_and_mute_before_the_matrix() {
    let (mut ctl, mut mix) = metered(8);
    // No matrix: nothing is heard, the meter shows it all the same.
    let samples = [0.25, -0.5].repeat(500);
    let mut p = VoiceParams::new(Arc::new(AudioBuffer::from_interleaved_stereo(RATE, samples)));
    p.out = VoiceOut::Busses(Sends::to(2, 1.0).with(63, 4.0));
    ctl.play(p).unwrap();
    ctl.set_bus(2, 0.5, Duration::ZERO, Curve::LINEAR).unwrap();
    assert!(left(&mut mix, 10).iter().all(|&s| s == 0.0));
    assert_eq!(peaks(&mut ctl), [(2, 0.125, 0.25), (63, 1.0, 2.0)], "also above full scale");
    left(&mut mix, 9);
    assert_eq!(peaks(&mut ctl), [], "only once per interval");
    ctl.mute_bus(63, true).unwrap();
    left(&mut mix, 11);
    assert_eq!(peaks(&mut ctl), [(2, 0.125, 0.25), (63, 1.0, 2.0)]);
    // Ten frames into the mute.
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert!(got[1].0 == 63 && close(got[1].1, 0.45) && close(got[1].2, 0.9), "{got:?}");
}

/// The device's channels are metered as they go out: behind the matrix, with what goes past the busses, before the
/// output is clipped.
#[test]
fn a_channel_reports_its_peak_behind_the_matrix() {
    let config = EngineConfig { report_rate_hz: 100, ..EngineConfig::new(RATE, 4) };
    let (mut ctl, mut mix) = engine(config);
    let channels = |ctl: &mut Controller| -> Vec<(usize, f32)> {
        let peak = |e| match e {
            Event::ChannelPeak { channel, peak } => Some((channel, peak)),
            _ => None,
        };
        ctl.poll_events().filter_map(peak).collect()
    };
    let run = |mix: &mut Mixer, frames: usize| {
        let mut out = vec![0.0; frames * 4];
        mix.process(&mut out);
        out
    };
    ctl.set_matrix(Matrix::new([Crosspoint { slot: 0, side: Side::Left, channel: 2, gain: 4.0 }]));
    let bus = ctl.play(sent(0.5, Sends::to(0, 1.0))).unwrap();
    let mut direct = VoiceParams::new(constant_buffer(1000, 0.25));
    direct.out = VoiceOut::Direct(0);
    let direct = ctl.play(direct).unwrap();
    let out = run(&mut mix, 10);
    assert_eq!(out[..4], [0.25, 0.25, 1.0, 0.0], "clipped");
    assert_eq!(channels(&mut ctl), [(0, 0.25), (1, 0.25), (2, 2.0)]);
    ctl.stop(bus).unwrap();
    ctl.stop(direct).unwrap();
    run(&mut mix, 100);
    channels(&mut ctl);
    run(&mut mix, 10);
    assert_eq!(channels(&mut ctl), [(0, 0.0), (1, 0.0), (2, 0.0)]);
    run(&mut mix, 10);
    assert_eq!(channels(&mut ctl), [], "at rest");
}

/// One loud sample is found wherever it lies: at any place of the vector, in any block, in a callback longer than
/// a block and than several intervals, and in the last of several callbacks of one interval.
#[test]
fn no_sample_escapes_the_meter() {
    for at in (0..12).chain(250..262).chain([511, 512, 998, 999]) {
        for value in [0.75, -0.75] {
            for callback in [1, 7, 256, 300, 1000] {
                let (mut ctl, mut mix) = setup(2);
                ctl.play(clicks(1000, &[(300, 0.25), (at, value)], Sends::to(0, 1.0))).unwrap();
                vec![0.0; 1000 * 2].chunks_mut(callback * 2).for_each(|out| mix.process(out));
                assert_eq!(peaks(&mut ctl), [(0, 0.75, 0.75)], "{at}, {callback}");
            }
        }
    }
    let (mut ctl, mut mix) = metered(8);
    ctl.play(clicks(800, &[(3, 0.75), (500, 0.5)], Sends::to(0, 1.0))).unwrap();
    left(&mut mix, 700);
    assert_eq!(peaks(&mut ctl), [(0, 0.75, 0.75)], "one report for many intervals");
}

#[test]
fn a_bus_that_falls_silent_reports_it_once() {
    let (mut ctl, mut mix) = metered(8);
    let mut run = |ctl: &mut Controller, reports: usize| {
        (0..reports).for_each(|_| drop(left(&mut mix, 10)));
        peaks(ctl).into_iter().map(|p| (p.0, p.1)).collect::<Vec<_>>()
    };
    // The voice ends.
    let mut p = sent(0.5, Sends::to(0, 1.0));
    p.end = Some(15);
    ctl.play(p.clone()).unwrap();
    assert_eq!(run(&mut ctl, 10), [(0, 0.5), (0, 0.5), (0, 0.0)]);
    // Digital silence is none at all, before a signal and after it.
    ctl.play(clicks(100, &[(35, 0.5)], Sends::to(1, 1.0))).unwrap();
    assert_eq!(run(&mut ctl, 20), [(1, 0.5), (1, 0.0)]);
    // Muted, or the fader down: silent until opened again.
    let id = ctl.play(sent(0.5, Sends::to(2, 1.0))).unwrap();
    ctl.set_bus(2, 0.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert_eq!(run(&mut ctl, 5), []);
    ctl.set_bus(2, 1.0, Duration::ZERO, Curve::LINEAR).unwrap();
    assert_eq!(run(&mut ctl, 1), [(2, 0.5)]);
    ctl.mute_bus(2, true).unwrap();
    assert_eq!(run(&mut ctl, 20).last(), Some(&(2, 0.0)));
    assert_eq!(run(&mut ctl, 20), []);
    ctl.mute_bus(2, false).unwrap();
    assert_eq!(run(&mut ctl, 4).last(), Some(&(2, 0.5)));
    ctl.stop(id).unwrap();
    assert_eq!(run(&mut ctl, 20).iter().filter(|p| p.1 == 0.0).count(), 1);
}

#[test]
fn voices_straight_to_the_device_have_no_meter() {
    let (mut ctl, mut mix) = metered(8);
    ctl.play(VoiceParams::new(constant_buffer(100, 0.5))).unwrap();
    left(&mut mix, 50);
    assert_eq!(peaks(&mut ctl), []);
}

#[test]
fn peaks_of_bad_samples_and_the_highest_levels_are_finite() {
    let (mut ctl, mut mix) = metered(64);
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX].into_iter().cycle().take(64) {
        let mut p = clicks(100, &[(2, value), (3, value)], Sends::to(0, 1e9).with(1, 1.0));
        p.gain = 1e9;
        ctl.play(p).unwrap();
    }
    ctl.set_bus(0, f32::INFINITY, Duration::ZERO, Curve::LINEAR).unwrap();
    ctl.set_bus(1, f32::NAN, Duration::ZERO, Curve::LINEAR).unwrap();
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert!(matches!(got[..], [(0, l, r)] if l > 1.0 && l.is_finite() && r.is_finite()), "{got:?}");
}

#[test]
fn a_full_queue_delays_peaks_the_final_zero_and_frozen_levels() {
    let (mut ctl, mut mix) = metered(1);
    let id = ctl.play(clicks(1000, &[(0, 0.25), (20, 0.75), (30, 0.5), (200, 0.125)], Sends::to(0, 1.0)));
    let id = id.unwrap();
    mix.process(&mut [0.0; 2]);
    fill_events(&mut ctl, &mut mix);
    ctl.set_bus(5, 0.0, Duration::from_millis(10), Curve::LINEAR).unwrap();
    left(&mut mix, 5);
    ctl.freeze_bus(5).unwrap();
    left(&mut mix, 100);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(!events.iter().any(|e| matches!(e, Event::BusPeak { .. } | Event::BusFrozen { .. })));
    left(&mut mix, 1);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(events.iter().any(|e| matches!(e, Event::BusFrozen { slot: 5, gain } if close(*gain, 0.5))));
    let peak = events.iter().find_map(|e| match e {
        Event::BusPeak { slot, left, .. } => Some((*slot, *left)),
        _ => None,
    });
    assert_eq!(peak, Some((0, 0.75)), "the loudest of the whole time");
    // Silent while there is no room: the zero comes once there is.
    fill_events(&mut ctl, &mut mix);
    left(&mut mix, 30);
    ctl.stop(id).unwrap();
    left(&mut mix, 30);
    let events: Vec<_> = ctl.poll_events().collect();
    assert!(events.iter().any(|e| matches!(e, Event::Finished { id: i, .. } if *i == id)));
    assert!(!events.iter().any(|e| matches!(e, Event::BusPeak { .. })));
    (0..5).for_each(|_| drop(left(&mut mix, 10)));
    assert_eq!(peaks(&mut ctl), [(0, 0.0, 0.0)]);
}

#[test]
fn peaks_never_crowd_out_finished_buffers() {
    let (mut ctl, mut mix) = metered(64);
    let buffer = constant_buffer(1000, 0.01);
    let ids: Vec<_> = (0..64)
        .map(|slot| {
            let mut p = VoiceParams::new(buffer.clone());
            p.loops = [vamp(0, 1000)].into();
            p.out = VoiceOut::Busses(Sends::to(slot, 1.0));
            ctl.play(p).unwrap()
        })
        .collect();
    // Nobody polls for long.
    (0..200).for_each(|_| drop(left(&mut mix, 10)));
    ids.iter().for_each(|&id| ctl.stop(id).unwrap());
    let freed = counting::allocations(|| mix.process(&mut [0.0; 40]));
    assert_eq!((freed, mix.active_voices()), (0, 0));
    let (mut ended, mut reports) = (Vec::new(), 0);
    for e in ctl.poll_events() {
        match e {
            Event::Finished { id, .. } => ended.push(id),
            Event::BusPeak { .. } => reports += 1,
            _ => {}
        }
    }
    ended.sort();
    assert_eq!(ended, ids);
    assert!(reports >= 29 * 64, "at least as many reports as the queue is made for: {reports}");
    assert_eq!(Arc::strong_count(&buffer), 1);
    left(&mut mix, 10);
    let zeros: Vec<_> = (0..64).map(|slot| (slot, 0.0, 0.0)).collect();
    left(&mut mix, 10);
    let got = peaks(&mut ctl);
    assert_eq!(got[got.len() - 64..], zeros, "every bus says that it is silent");
}

#[test]
fn faders_held_and_meters_never_allocate_on_the_audio_thread() {
    let (mut ctl, mut mix) = metered(8);
    let all = (0..MAX_BUSSES).fold(Sends::NONE, |s, slot| s.with(slot, 0.1));
    ctl.play(sent(0.1, all)).unwrap();
    let mut out = vec![0.0; 700 * 2];
    let (mut total, mut reports, mut answers) = (0, 0, 0);
    for round in 0..12 {
        for slot in 0..MAX_BUSSES {
            ctl.set_bus(slot, 0.1 * round as f32, Duration::from_millis(100), Curve::S).unwrap();
            ctl.hold_bus(slot, true).unwrap();
            if slot % 2 == 0 {
                ctl.freeze_bus(slot).unwrap();
            }
            ctl.mute_bus(slot, round % 3 == 0).unwrap();
        }
        for frames in [5, 300] {
            total += counting::allocations(|| mix.process(&mut out[..frames * 2]));
        }
        for e in ctl.poll_events() {
            reports += usize::from(matches!(e, Event::BusPeak { .. }));
            answers += usize::from(matches!(e, Event::BusFrozen { .. }));
        }
    }
    assert!(reports > 0);
    assert_eq!((total, answers), (0, 12 * MAX_BUSSES / 2));
}
