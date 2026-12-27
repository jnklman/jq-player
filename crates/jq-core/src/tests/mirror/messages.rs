//! What MIDI and OSC cues send, held back.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// Counts what is sent.
struct Out(Arc<AtomicUsize>);

impl crate::osc::OscOut for Out {
    fn send(&self, _: &str, _: &[u8]) -> Result<(), jq_i18n::Detail> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl crate::midi::MidiSink for Out {
    fn send(&mut self, _: &CueName, messages: Vec<Vec<u8>>) -> Result<(), jq_i18n::Detail> {
        self.0.fetch_add(messages.len(), Ordering::Relaxed);
        Ok(())
    }
}

fn midi_cue(number: &str) -> Cue {
    let messages = vec![MidiMessage::ProgramChange { channel: 1, program: 3 }];
    control(number, CueKind::Midi(MidiCue { messages }))
}

/// An OSC cue to a device with an address, then a MIDI cue and a sound, one after the other.
fn rig() -> (Rig, Arc<AtomicUsize>) {
    let mut rig = Rig::new(vec![
        with_follow(osc_cue("1", Some("desk"), &["/a", "/b"]), FollowWhen::End),
        with_follow(midi_cue("2"), FollowWhen::End),
        sound("3", "len900.wav"),
    ]);
    let mut settings = rig.runner.settings().clone();
    settings.osc_hosts.insert("desk".into(), "127.0.0.1:9".into());
    rig.runner.set_settings(settings);
    let mut show = rig.runner.show().clone();
    let (id, name, host) = ("desk".into(), "Desk".into(), String::new());
    show.devices.push(NetDevice { id, name, host, port: 9, template: None });
    rig.runner.set_show(show);
    (rig, Arc::default())
}

#[test]
fn held_messages_are_listed_and_the_cues_take_their_course() {
    let (mut rig, sent) = rig();
    rig.runner.set_osc_out(Box::new(Out(sent.clone())));
    rig.runner.set_midi_out(Some(Box::new(Out(sent.clone()))));
    rig.runner.hold_messages(true);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(rig.active(), ["3"]);
    assert_eq!(sent.load(Ordering::Relaxed), 0);
    assert!(rig.runner.take_notices().iter().all(|notice| matches!(notice, Notice::NotPreloaded { .. })));
    let held = rig.runner.take_held_messages();
    assert_eq!(held.iter().map(|held| held.name.number.as_str()).collect::<Vec<_>>(), ["1", "2"]);
    assert!(held.iter().all(|held| held.problem.is_none()), "{held:?}");
    assert_eq!(rig.runner.held_messages().len(), 0);
    // One is sent after all.
    rig.runner.send_held(&held[0]).unwrap();
    assert_eq!(sent.load(Ordering::Relaxed), 2);
    rig.runner.send_held(&held[1]).unwrap();
    assert_eq!(sent.load(Ordering::Relaxed), 3);
    rig.runner.hold_messages(false);
    rig.act(Action::ResetShow);
    rig.act(Action::Go);
    rig.run(50);
    assert_eq!(sent.load(Ordering::Relaxed), 6);
    assert_eq!(rig.runner.held_messages().len(), 0);
}

#[test]
fn what_would_not_get_out_from_here_is_said_with_it() {
    let (mut rig, _) = rig();
    rig.runner.set_settings(LocalSettings::default());
    rig.runner.hold_messages(true);
    rig.act(Action::Go);
    rig.run(50);
    assert!(rig.runner.take_notices().iter().all(|notice| matches!(notice, Notice::NotPreloaded { .. })));
    let problems: Vec<_> = rig.runner.held_messages().map(|held| held.problem.clone()).collect();
    let [Some(osc), Some(midi)] = &problems[..] else { panic!("{problems:?}") };
    assert!(matches!(osc, jq_i18n::Detail::RunnerOscNoAddress { .. }), "{osc:?}");
    assert!(matches!(midi, jq_i18n::Detail::RunnerNoMidiOutput), "{midi:?}");
}

#[test]
fn only_the_latest_are_kept() {
    let mut rig = Rig::new((0..3).map(|i| osc_cue(&i.to_string(), None, &["/a"])).collect());
    rig.runner.hold_messages(true);
    let ids: Vec<CueId> = rig.runner.show().cues.iter().map(|cue| cue.id).collect();
    for i in 0..1000 {
        rig.act(Action::StartCue(ids[i % 3]));
        rig.run(10);
    }
    let held: Vec<_> = rig.runner.held_messages().collect();
    assert_eq!(held.len(), 200);
    assert_eq!(held[199].cue, ids[999 % 3]);
    assert!(held[0].at < held[199].at);
}

#[test]
fn a_state_that_is_taken_on_sends_and_lists_nothing() {
    let (mut lead, _) = rig();
    lead.act(Action::Go);
    lead.run(300);
    let (mut beside, sent) = rig();
    beside.runner.set_osc_out(Box::new(Out(sent.clone())));
    beside.runner.set_midi_out(Some(Box::new(Out(sent.clone()))));
    beside.runner.hold_messages(true);
    // The cues have ids of their own in each show.
    beside.runner.set_show(lead.runner.show().clone());
    (beside.t0, beside.ms) = (lead.t0, lead.ms);
    let snapshot = lead.runner.snapshot(lead.now());
    beside.runner.take_over_state(&snapshot, Duration::ZERO, lead.now());
    for _ in 0..200 {
        if beside.active().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
            beside.run(10);
        }
    }
    beside.run(200);
    assert_eq!(beside.active(), ["3"]);
    assert_eq!(sent.load(Ordering::Relaxed), 0);
    assert!(beside.runner.held_messages().len() == 0 && beside.runner.take_held_messages().is_empty());
}
