//! OSC and MIDI coming in.

use super::*;

#[test]
fn osc_is_received_as_packets_and_as_text_on_ports_of_their_own() {
    let dir = tempdir("osc-ports");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let (tx, received) = mpsc::channel();
    session.midi_tx = tx;
    // Two ports that are free.
    let ports = {
        let free = || std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        [free(), free()].map(|socket| socket.local_addr().unwrap().port())
    };
    let packet = osc::encode(&jq_show::OscMessage { address: "/panic".into(), args: vec![] }).unwrap();
    let out = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let next = || match received.recv_timeout(Duration::from_secs(60)) {
        Ok(Request::Osc(messages)) => messages,
        _ => panic!("no OSC came in"),
    };
    // Then exchanged.
    for [packets, text] in [ports, [ports[1], ports[0]]] {
        let mut notices = Vec::new();
        let settings = LocalSettings {
            osc_listen: Some(packets),
            osc_text_listen: Some(text),
            ..session.settings.clone()
        };
        session.set_settings(settings, &mut notices).unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        out.send_to(&packet, ("127.0.0.1", packets)).unwrap();
        assert_eq!(next(), [("/panic".to_owned(), vec![])]);
        out.send_to(b"/go\n/stop", ("127.0.0.1", text)).unwrap();
        assert_eq!(next(), [("/go".to_owned(), vec![]), ("/stop".to_owned(), vec![])]);
    }
    // One port cannot take both.
    let mut notices = Vec::new();
    let settings = LocalSettings { osc_listen: Some(ports[0]), ..session.settings.clone() };
    session.set_settings(settings, &mut notices).unwrap();
    assert!(
        matches!(&notices[..], [Notice::OscListenFailed { port, .. }] if *port == ports[0]),
        "{notices:?}"
    );
    assert_eq!(session.osc_text_in.view().listening, Some(ports[0]), "the other still listens");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_addresses_osc_may_come_from_take_effect_at_once() {
    let dir = tempdir("osc-senders");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    session.output = AudioOutput::null(48_000, 2, 1).0;
    session.audio_error = None;
    let port = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let mut set = |allow_only: bool, allowed: &[&str]| {
        let settings = LocalSettings {
            osc_listen: Some(port),
            osc_allow_only: allow_only,
            osc_allowed: allowed.iter().map(|&entry| entry.into()).collect(),
            ..session.settings.clone()
        };
        let mut notices = Vec::new();
        let set = session.set_settings(settings, &mut notices);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(session.osc_in.view().listening, Some(port));
        set.map(|()| session.osc_in.allowed.clone())
    };
    assert_eq!(set(false, &["10.0.0.5"]), Ok(None));
    assert_eq!(set(true, &["10.0.0.5"]), Ok(Some(vec!["10.0.0.5".parse().unwrap()])));
    assert_eq!(set(true, &["10.0.0.5", "desk"]), Err(AppError::OscSender { entry: "desk".into() }.into()));
    assert_eq!(set(true, &[]), Ok(Some(vec![])));
    assert_eq!(set(false, &[]), Ok(None));
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn show_mode_ends_learning_a_cues_midi_control() {
    let dir = tempdir("learning");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cue = add_wait(&mut session);
    session.learning = Some(LearnTarget::Cue { cue });
    session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert_eq!(session.learning, None, "the next control pressed acts");
    // A global action can be learned in show mode too.
    session.learning = Some(LearnTarget::Action { action: ControlAction::Go });
    session.set_show_mode(false, &mut Vec::new()).unwrap();
    session.set_show_mode(true, &mut Vec::new()).unwrap();
    assert!(session.learning.is_some());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn midi_on_the_selected_cue_goes_to_the_ui() {
    let dir = tempdir("midi-selected");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    midi::learn(&mut session.settings.midi, ControlAction::FadeCue, note);
    let mut for_ui = Vec::new();
    session.handle_midi(&[0x90, 60, 100], &mut Vec::new(), &mut for_ui);
    session.handle_midi(&[0x80, 60, 0], &mut Vec::new(), &mut for_ui);
    assert_eq!(for_ui, [ControlAction::FadeCue], "once, when pressed");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// What a MIDI control or an OSC button started is released when it is let go of, whatever it is for by then.
#[test]
fn letting_go_releases_what_the_press_started() {
    let dir = tempdir("held");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let id = add_wait(&mut session);
    let note = jq_core::midi::MidiTrigger::Note { channel: 0, note: 60 };
    let mut cue = session.editor.show().cue(id).unwrap().clone();
    (cue.release_trigger, cue.second_trigger, cue.midi_trigger) = (true, SecondTrigger::Stop, Some(note));
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue.clone()) }).unwrap();
    let links = BoardOp::AddLinks { page: None, cell: Cell::new(0, 0), cues: vec![id] };
    edit(&mut session, EditOp::Board(links)).unwrap();
    let midi = |session: &mut Session, message: [u8; 3]| {
        session.handle_midi(&message, &mut Vec::new(), &mut Vec::new());
        session.runner.running_roots()
    };
    assert_eq!(midi(&mut session, [0x90, 60, 100]), [id]);
    cue.midi_trigger = None;
    edit(&mut session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    assert!(midi(&mut session, [0x80, 60, 0]).is_empty(), "though the note is no trigger any more");
    let press = |session: &mut Session, down: i32| {
        let messages = osc::decode_text(format!("/board/press/1/1 {down}").as_bytes());
        session.handle_osc(messages, &mut Vec::new(), &mut Vec::new());
        session.runner.running_roots()
    };
    assert_eq!(press(&mut session, 1), [id]);
    assert!(press(&mut session, 0).is_empty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Toggling the pause of several cues makes them alike, instead of swapping which of them is paused.
#[test]
fn toggling_the_pause_of_several_cues_makes_them_alike() {
    use jq_core::Action;
    let dir = tempdir("pause-alike");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
    let now = Instant::now();
    cues.iter().for_each(|cue| session.act(Action::StartCue(*cue), now));
    session.act(Action::PauseCue(cues[0]), now);
    let toggle = |session: &mut Session| {
        session.act_all(cues.iter().map(|cue| Action::TogglePauseCue(*cue)).collect(), now);
        cues.iter().map(|cue| session.runner.toggling_pauses(&[*cue])).collect::<Vec<_>>()
    };
    assert_eq!(toggle(&mut session), [false, false], "one still ran: both paused");
    assert_eq!(toggle(&mut session), [true, true], "both resumed");
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn osc_on_the_selected_cues_goes_to_the_ui_and_comes_back() {
    let dir = tempdir("osc-selected");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..3).map(|_| add_wait(&mut session)).collect();
    let sent = |address: &str| vec![(address.to_owned(), Vec::new())];
    let (mut notices, mut for_ui) = (Vec::new(), Vec::new());
    session.handle_osc(sent("/cue/selected/start"), &mut notices, &mut for_ui);
    assert!(session.runner.running_roots().is_empty(), "not known here");
    let message = for_ui.pop().expect("left to the UI");
    let mut selected = vec![cues[0], cues[2]];
    session.osc_message(message, Some(&selected), &mut notices, &mut for_ui);
    let mut running = session.runner.running_roots();
    running.sort();
    selected.sort();
    assert_eq!(running, selected);
    session.handle_osc(sent("/cue/running/stop"), &mut notices, &mut for_ui);
    assert!(session.runner.running_roots().is_empty());
    assert!(for_ui.is_empty());
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Arming by OSC edits the show: several cues as one undo step, and nothing in show mode.
#[test]
fn osc_arms_and_disarms_cues() {
    let dir = tempdir("osc-armed");
    let (writer, _notices) = Writer::spawn();
    let mut session = open_session(&dir, &writer);
    let cues: Vec<CueId> = (0..2).map(|_| add_wait(&mut session)).collect();
    let toggle = |session: &mut Session| {
        let message = ("/cue/*/armed/toggle".to_owned(), Vec::new());
        session.handle_osc(vec![message], &mut Vec::new(), &mut Vec::new())
    };
    let disarmed = |session: &Session| {
        cues.iter().map(|&id| session.editor.show().cue(id).unwrap().disarmed).collect::<Vec<_>>()
    };
    assert!(toggle(&mut session));
    assert_eq!(disarmed(&session), [true, true]);
    edit(&mut session, EditOp::Undo).unwrap();
    assert_eq!(disarmed(&session), [false, false], "one step");
    let one = session.editor.show().cue(cues[1]).unwrap().clone();
    edit(&mut session, EditOp::UpdateCues { cues: vec![Cue { disarmed: true, ..one }] }).unwrap();
    assert!(toggle(&mut session));
    assert_eq!(disarmed(&session), [false, false], "where they differ all are armed");
    session.settings.show_mode = true;
    assert!(!toggle(&mut session));
    assert_eq!(disarmed(&session), [false, false]);
    drop(session);
    writer.flush_all();
    std::fs::remove_dir_all(dir).unwrap();
}
