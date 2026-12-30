//! OSC and MIDI cues, stopwatches.

use super::*;

/// Target and packet of each sent OSC message.
type Sent = Vec<(String, Vec<u8>)>;

/// Records OSC packets instead of sending them.
#[derive(Clone, Default)]
struct OscRecorder(Arc<Mutex<Sent>>);

impl osc::OscOut for OscRecorder {
    fn send(&self, target: &str, packet: &[u8]) -> Result<(), jq_i18n::Detail> {
        self.0.lock().unwrap().push((target.into(), packet.to_vec()));
        Ok(())
    }
}

#[test]
fn osc_cue_sends_to_its_device_and_continues() {
    let mut rig = Rig::new(vec![
        with_follow(osc_cue("1", Some("lx"), &["/pb/1/go", "/pb/2/go"]), FollowWhen::Start),
        sound("2", "len300.wav"),
    ]);
    let mut show = rig.runner.show().clone();
    show.devices.push(NetDevice {
        id: "lx".into(),
        name: "Licht".into(),
        host: "10.0.0.5".into(),
        port: 8000,
        template: None,
    });
    rig.runner.set_show(show);
    let recorder = OscRecorder::default();
    rig.runner.set_osc_out(Box::new(recorder.clone()));
    rig.act(Action::Go);
    rig.run(20);
    let sent = recorder.0.lock().unwrap().clone();
    let addresses: Vec<_> = sent.iter().map(|(t, p)| (t.as_str(), osc::decode(p)[0].0.clone())).collect();
    assert_eq!(addresses, [("10.0.0.5:8000", "/pb/1/go".into()), ("10.0.0.5:8000", "/pb/2/go".into())]);
    assert_eq!(rig.active(), ["2"], "light and sound on one GO");
}

#[test]
fn broken_osc_cue_reports_and_keeps_the_chain() {
    let mut rig = Rig::new(vec![
        with_follow(osc_cue("1", Some("weg"), &["/go"]), FollowWhen::End),
        sound("2", "len300.wav"),
    ]);
    rig.runner.set_osc_out(Box::new(OscRecorder::default()));
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(|n| matches!(
            n,
            Notice::CueFailed { error: jq_i18n::Detail::RunnerOscDeviceMissing { device }, .. } if device == "weg"
        )),
        "{notices:?}"
    );
}

#[derive(Clone, Default)]
pub(super) struct MidiRecorder(Arc<Mutex<Vec<Vec<u8>>>>);

impl MidiRecorder {
    pub(super) fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl midi::MidiSink for MidiRecorder {
    fn send(&mut self, _: &CueName, messages: Vec<Vec<u8>>) -> Result<(), jq_i18n::Detail> {
        self.0.lock().unwrap().extend(messages);
        Ok(())
    }
}

#[test]
fn midi_cue_sends_its_messages_and_continues() {
    let mut cue = Cue::new(CueKind::Midi(MidiCue {
        messages: vec![
            MidiMessage::ProgramChange { channel: 0, program: 3 },
            MidiMessage::Msc { device: 127, command: MscCommand::Go, cue: "5".into(), list: String::new() },
        ],
    }));
    cue.number = "1".into();
    let mut rig = Rig::new(vec![with_follow(cue, FollowWhen::Start), sound("2", "len300.wav")]);
    let recorder = MidiRecorder::default();
    rig.runner.set_midi_out(Some(Box::new(recorder.clone())));
    rig.act(Action::Go);
    rig.run(20);
    let sent = recorder.0.lock().unwrap().clone();
    assert_eq!(sent, [vec![0xc0, 3], vec![0xf0, 0x7f, 127, 0x02, 0x7f, 0x01, b'5', 0xf7]]);
    assert_eq!(rig.active(), ["2"]);
}

#[test]
fn midi_cue_without_output_reports_and_continues() {
    let mut cue =
        Cue::new(CueKind::Midi(MidiCue { messages: vec![MidiMessage::NoteOff { channel: 0, note: 1 }] }));
    cue.number = "1".into();
    let mut rig = Rig::new(vec![with_follow(cue, FollowWhen::Start), sound("2", "len300.wav")]);
    rig.act(Action::Go);
    rig.run(20);
    assert_eq!(rig.active(), ["2"]);
    let notices = rig.runner.take_notices();
    assert!(
        notices.iter().any(
            |n| matches!(n, Notice::CueFailed { error, .. } if *error == jq_i18n::Detail::RunnerNoMidiOutput)
        ),
        "{notices:?}"
    );
}

#[test]
fn stopwatches_run_by_cue_and_command_regardless_of_stop_all() {
    let mut rig = Rig::new(vec![
        control(
            "1",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Start }),
        ),
        control(
            "2",
            CueKind::Stopwatch(StopwatchCue { stopwatch: Some("w".into()), action: StopwatchAction::Stop }),
        ),
        control("3", CueKind::Stopwatch(StopwatchCue { stopwatch: None, action: StopwatchAction::Start })),
    ]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show.clone());
    let watch = |rig: &Rig| rig.runner.state(rig.now()).stopwatches[0].clone();
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false));
    rig.act(Action::Go);
    rig.run(1300);
    rig.act(Action::StopAll);
    rig.act(Action::PauseAll);
    rig.run(200);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (1, true), "whole seconds, rounded down");
    rig.act(Action::Go);
    rig.run(1000);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (1, false), "stood still");
    let now = rig.now();
    rig.runner.stopwatch("w", StopwatchAction::Start, now);
    rig.run(700);
    assert_eq!(watch(&rig).elapsed, 2, "runs on from its time (2.2 s)");
    rig.runner.control(Control::Stopwatch { watch: "w".into(), action: StopwatchAction::Restart }, now);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, true));
    rig.runner.stopwatch("w", StopwatchAction::Reset, now);
    assert_eq!((watch(&rig).elapsed, watch(&rig).running), (0, false));
    rig.act(Action::Go);
    assert_eq!(rig.runner.take_notices(), [Notice::NoStopwatchChosen { cue: number("3") }]);
    show.stopwatches.clear();
    rig.runner.set_show(show);
    assert!(rig.runner.state(rig.now()).stopwatches.is_empty());
}

#[test]
fn a_countdown_counts_down_into_overtime() {
    let mut rig = Rig::new(vec![control(
        "1",
        CueKind::Stopwatch(StopwatchCue { stopwatch: Some("p".into()), action: StopwatchAction::Restart }),
    )]);
    let mut show = rig.runner.show().clone();
    show.stopwatches.push(Stopwatch { id: "p".into(), name: "Pause".into(), countdown: Some(2.0) });
    show.stopwatches.push(Stopwatch { id: "w".into(), name: "Vorstellung".into(), countdown: None });
    rig.runner.set_show(show);
    let watch = |rig: &Rig, i: usize| rig.runner.state(rig.now()).stopwatches[i].clone();
    assert_eq!(watch(&rig, 0).remaining, Some(2), "stands at its start time");
    assert_eq!(watch(&rig, 1).remaining, None, "counts up");
    rig.act(Action::Go);
    assert_eq!(watch(&rig, 0).remaining, Some(2), "just started");
    rig.run(400);
    assert_eq!(watch(&rig, 0).remaining, Some(2), "whole seconds, rounded up");
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(1));
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(0), "the second it runs out");
    rig.run(1000);
    assert_eq!(watch(&rig, 0).remaining, Some(-1), "runs on past 0");
    assert!(watch(&rig, 0).running);
    let now = rig.now();
    rig.runner.stopwatch("p", StopwatchAction::Reset, now);
    assert_eq!(watch(&rig, 0).remaining, Some(2));
}
