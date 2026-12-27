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
