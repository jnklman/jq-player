//! Outputs that fail or come back.

use super::*;

#[test]
fn an_unplugged_device_keeps_its_name() {
    let dir = tempdir("device-names");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = "wasapi:{0.0.0.00000000}.{1234}".to_string();
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    session.settings.device = Some(id.clone());
    session.remember_device_names();
    let name = session.output.info().device.clone();
    assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));

    // Not open (unplugged): the last known name stays, and is saved.
    session.audio_error = Some(AudioError::DeviceNotFound(id.clone()));
    session.remember_device_names();
    assert_eq!(session.settings.device_names, BTreeMap::from([(id.clone(), name.clone())]));
    writer.flush_all();
    let saved = LocalSettings::load(&dir.join("settings.json"), "x").unwrap();
    assert_eq!(saved.device_names, BTreeMap::from([(id, name)]));

    // A device no longer set is forgotten; settings never set the names.
    session.settings.device = Some("other".into());
    session.remember_device_names();
    assert!(session.settings.device_names.is_empty());
    session.audio_error = None;
    let mut settings = session.settings.clone();
    settings.device_names.insert("x".into(), "y".into());
    session.set_settings(settings, &mut Vec::new()).ok();
    assert!(!session.settings.device_names.contains_key("x"));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_device_failing_again_is_not_told_again() {
    let dir = tempdir("failing-again");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let busy = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = busy.local_addr().unwrap().port();
    let failures = |session: &mut Session, mut notices: Vec<Notice>| {
        // The MIDI port is opened in the background.
        let start = Instant::now();
        while session.midi_error.is_none() && start.elapsed() < Duration::from_secs(10) {
            session.midi_tick(&mut notices);
            std::thread::sleep(Duration::from_millis(1));
        }
        let failed = |n: &&Notice| matches!(n, Notice::MidiFailed { .. } | Notice::OscListenFailed { .. });
        notices.iter().filter(failed).count()
    };
    let mut notices = Vec::new();
    let settings = LocalSettings {
        midi_in: Some("no such port".into()),
        osc_listen: Some(port),
        ..session.settings.clone()
    };
    session.set_settings(settings, &mut notices).unwrap();
    assert_eq!(failures(&mut session, notices), 2);

    // Switching modes tries both again, quietly.
    for show_mode in [true, false] {
        let mut notices = Vec::new();
        let settings = LocalSettings { show_mode, ..session.settings.clone() };
        session.set_settings(settings, &mut notices).unwrap();
        assert_eq!(failures(&mut session, notices), 0);
        assert!(session.midi_error.is_some() && session.osc_in.error.is_some());
    }

    // Another port failing for the same reason is told.
    let other = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let mut notices = Vec::new();
    let port = other.local_addr().unwrap().port();
    let settings = LocalSettings { osc_listen: Some(port), ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    assert!(matches!(&notices[..], [Notice::OscListenFailed { port: p, .. }] if *p == port), "{notices:?}");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_device_does_not_block_settings_while_cues_run() {
    // Changed audio settings: reopened, refused while cues run.
    assert_eq!(audio_reopen(true, false, true), Ok(true));
    assert!(audio_reopen(true, true, false).is_err());
    // Only failed or lost: tried again while idle, else left alone.
    assert_eq!(audio_reopen(false, true, true), Ok(true));
    assert_eq!(audio_reopen(false, true, false), Ok(false), "e.g. entering show mode mid-show");
    assert_eq!(audio_reopen(false, false, false), Ok(false));
}

#[test]
fn a_reopened_runner_keeps_the_stopwatches() {
    let watch = Stopwatch { id: "w".into(), name: "Pause".into(), countdown: Some(600.0) };
    let show = Show { stopwatches: vec![watch], ..Show::default() };
    let runner = |output: &mut Vec<AudioOutput>| {
        let (out, controller) = AudioOutput::null(48_000, 2, 4);
        output.push(out);
        Runner::new(show.clone(), PathBuf::new(), LocalSettings::default(), controller, Arc::new(FileLoader))
    };
    let mut outputs = Vec::new();
    let mut old = runner(&mut outputs);
    let start = Instant::now();
    let action = jq_show::StopwatchAction::Start;
    old.control(jq_core::Control::Stopwatch { watch: "w".into(), action }, start);
    let mut new = runner(&mut outputs);
    old.carry_over(&mut new);
    let later = start + Duration::from_secs(90);
    let w = &new.state(later).stopwatches[0];
    assert_eq!((w.running, w.elapsed, w.remaining), (true, 90, Some(510)));
}

/// A changed device is refused while a cue runs and changes nothing; told to stop the cues it is opened, and what
/// played has faded out on the old one.
#[test]
fn cues_are_stopped_for_another_device_if_told_to() {
    let dir = tempdir("stop-for-device");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
    let hears = heard.clone();
    sinks::plug_in("@stop-before", 2, move |samples, _| {
        hears.lock().unwrap().extend(samples.iter().step_by(2).copied());
    });
    sinks::plug_in("@stop-after", 2, |_, _| {});
    let on = |device: &str, session: &Session| LocalSettings {
        device: Some(device.into()),
        ..session.settings.clone()
    };
    session.set_settings(on("@stop-before", &session), &mut Vec::new()).unwrap();

    // A constant level, so that a cut would be a step.
    let frames = 48_000 * 20;
    let mut wav = crate::remote::render::wav_header(frames).to_vec();
    (0..frames * 2).for_each(|_| wav.extend_from_slice(&16_000i16.to_le_bytes()));
    std::fs::write(dir.join("level.wav"), wav).unwrap();
    let cue = Cue::new(CueKind::Sound(SoundCue::new(dir.join("level.wav").to_string_lossy())));
    let id = cue.id;
    let show = Show { cues: vec![cue], ..session.editor.show().clone() };
    session.runner.set_show(show);
    session.runner.handle(jq_core::Action::GoCue(id), Instant::now());
    let loud = |heard: &[f32]| heard.last().is_some_and(|sample| *sample > 0.3);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !loud(&heard.lock().unwrap()) {
        assert!(Instant::now() < deadline, "nothing is heard: {:?}", session.runner.take_notices());
        session.runner.tick(Instant::now());
        std::thread::sleep(Duration::from_millis(2));
    }

    let busy = Err(AppError::AudioDeviceBusy.into());
    assert_eq!(session.set_settings(on("@stop-after", &session), &mut Vec::new()), busy);
    assert_eq!(session.settings.device.as_deref(), Some("@stop-before"));
    // What needs no other device, or is refused for something else, stops nothing.
    let other = LocalSettings { fade_all: 7.0, ..session.settings.clone() };
    session.apply_settings(other, true, &mut Vec::new()).unwrap();
    let wrong = LocalSettings { fade_all: -1.0, ..on("@stop-after", &session) };
    assert!(session.apply_settings(wrong, true, &mut Vec::new()).is_err());
    assert!(!session.runner.is_idle(), "plays on");

    session.apply_settings(on("@stop-after", &session), true, &mut Vec::new()).unwrap();
    assert_eq!(session.settings.device.as_deref(), Some("@stop-after"));
    assert!(session.runner.is_idle() && session.audio_error.is_none());
    let heard = heard.lock().unwrap();
    assert_eq!(heard.last(), Some(&0.0), "faded out before the device was closed");
    let step = heard.windows(2).map(|pair| pair[0] - pair[1]).fold(0.0, f32::max);
    assert!(step < 0.05, "cut off: {step}");
    drop(heard);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
