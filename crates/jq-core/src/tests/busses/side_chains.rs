//! Compressors and gates that go by a bus of the show: which one the engine is told, whatever becomes of the busses.

use super::effect_cues::{about, db, effect_cue, set_chain, stands_still};
use super::fades::{no_trouble, start, with_cue};
use super::live::{control, reset};
use super::*;

/// How far [`by`] lowers while its bus is at the level of the files (6 dB below full scale).
const DOWN: f64 = -19.0;

/// A compressor that does nothing but lower, by the bus `bus`, or by its own signal.
fn by(bus: Option<&str>) -> Effect {
    Effect::new(EffectKind::Compressor(Compressor {
        threshold_db: -26.0,
        ratio: 20.0,
        knee_db: 0.0,
        attack: 0.001,
        release: 0.01,
        gain_db: 0.0,
        side_chain: bus.map(String::from),
        ..Compressor::default()
    }))
}

/// A gate that is closed to silence but while the bus `bus` is heard.
fn gate(bus: Option<&str>) -> Effect {
    Effect::new(EffectKind::Gate(Gate {
        threshold_db: -26.0,
        range_db: -80.0,
        attack: 0.001,
        hold: 0.02,
        release: 0.05,
        side_chain: bus.map(String::from),
        ..Gate::default()
    }))
}

const SPEECH: Option<&str> = Some("speech");

/// Cue 1, the music, plays in the foyer (channels 3 and 4), cue 2, the speech, only on a bus of its own. The effects are
/// the music's or, `on_bus`, the foyer's.
fn rig(on_bus: bool, effects: Vec<Effect>, more: Vec<Cue>) -> Rig {
    let mut cues = vec![on_busses("1", &[send("foyer", 0.0)]), on_busses("2", &[send("speech", 0.0)])];
    cues.extend(more);
    cues.iter_mut().for_each(|cue| cue.others = None);
    let show = show_of(cues, &[("main", 0.0), ("foyer", 0.0), ("side", 0.0), ("speech", 0.0)]);
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.runner.set_file_lengths(HashMap::from([(PathBuf::from("media").join("len60000.wav"), 60.0)]));
    rig.run(20);
    if on_bus {
        edit_show(&mut rig, |show| show.busses[1].effects = effects.into());
    } else {
        set_chain(&mut rig, "1", effects);
    }
    rig
}

#[test]
fn it_lowers_by_the_level_of_its_bus() {
    for on_bus in [false, true] {
        let mut rig = rig(on_bus, vec![by(SPEECH)], vec![]);
        start(&mut rig, "1");
        about(db(&mut rig, 500), 0.0);
        start(&mut rig, "2");
        about(db(&mut rig, 500), DOWN);
        edit_show(&mut rig, |show| show.busses[3].level_db = -10.0);
        about(db(&mut rig, 500), DOWN + 9.5);
        stands_still(&mut rig);
        with_cue(&mut rig, "2", Action::StopCue);
        about(db(&mut rig, 500), 0.0);
        no_trouble(&mut rig);
    }
}

/// The bus is taken out and put back, the order turned round, others come in front: it goes by the same bus all along,
/// and by none while that is not there.
#[test]
fn it_follows_its_bus_whatever_becomes_of_the_list() {
    for on_bus in [false, true] {
        let mut rig = rig(on_bus, vec![by(SPEECH)], vec![]);
        start(&mut rig, "1");
        start(&mut rig, "2");
        about(db(&mut rig, 500), DOWN);
        let before = rig.runner.show().clone();
        edit_show(&mut rig, |show| show.busses[1..].reverse());
        for _ in 0..30 {
            about(db(&mut rig, 10), DOWN);
        }
        edit_show(&mut rig, |show| show.busses.insert(1, Bus::new("new", "New")));
        about(db(&mut rig, 300), DOWN);
        edit_show(&mut rig, |show| show.busses.retain(|bus| bus.id != "speech"));
        about(db(&mut rig, 500), 0.0);
        // Another bus in its place is not taken for it.
        edit_show(&mut rig, |show| show.busses.push(Bus::new("other", "Other")));
        about(db(&mut rig, 500), 0.0);
        rig.runner.set_show(before);
        about(db(&mut rig, 500), DOWN);
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

/// A bus that waits for a slot, as those of removed ones are still in use, is heard once it has one.
#[test]
fn it_waits_with_its_bus_for_a_slot() {
    let mut rig = rig(false, vec![by(Some("late"))], vec![]);
    let all = |show: &mut Show, named: &str| {
        let more = (0..MAX_BUSSES - 4).map(|i| Bus::new(format!("{named}{i}"), format!("{named}{i}")));
        show.busses.truncate(4);
        show.busses.extend(more);
    };
    edit_show(&mut rig, |show| all(show, "a"));
    start(&mut rig, "1");
    rig.run(100);
    // All at once: the slots of the old ones are free only after the next matrix.
    edit_show(&mut rig, |show| {
        all(show, "b");
        show.busses[4] = Bus::new("late", "Late");
        *show.cues[1].kind.busses_mut().unwrap() = vec![send("late", 0.0)];
    });
    rig.run(300);
    start(&mut rig, "2");
    about(db(&mut rig, 1000), DOWN);
    no_trouble(&mut rig);
}

/// The choice is part of the state an effect cue holds: there at once and without a step, and back with a reset.
#[test]
fn an_effect_cue_brings_its_choice() {
    for on_bus in [false, true] {
        let targets = match on_bus {
            true => Targets::BusEffects { bus_effects: "foyer".into() },
            false => Targets::Bus { bus: "foyer".into() },
        };
        let cue = effect_cue("3", targets, vec![by(SPEECH)], 0.3);
        let mut rig = rig(on_bus, vec![by(Some("side"))], vec![cue]);
        start(&mut rig, "1");
        start(&mut rig, "2");
        about(db(&mut rig, 500), 0.0);
        let saved = rig.runner.show().clone();
        start(&mut rig, "3");
        let steps: Vec<f32> = rig.render(700).chunks(4).map(|frame| frame[2]).collect();
        assert!(steps.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 0.2), "{steps:?}");
        about(db(&mut rig, 10), DOWN);
        assert_eq!(rig.runner.show(), &saved);
        stands_still(&mut rig);
        match on_bus {
            true => reset(&mut rig, Some("foyer")),
            false => {
                let cue = id_of(&rig, "1");
                control(&mut rig, Control::Reset { cue, fade: 0.0 });
            }
        }
        about(db(&mut rig, 700), 0.0);
        no_trouble(&mut rig);
    }
}

/// One that an effect cue adds goes by its bus as well, also if that is edited meanwhile.
#[test]
fn an_added_one_goes_by_its_bus() {
    let targets = Targets::BusEffects { bus_effects: "foyer".into() };
    let mut rig = rig(true, vec![], vec![effect_cue("3", targets, vec![by(SPEECH)], 0.1)]);
    start(&mut rig, "1");
    start(&mut rig, "2");
    start(&mut rig, "3");
    about(db(&mut rig, 700), DOWN);
    let before = rig.runner.show().clone();
    edit_show(&mut rig, |show| show.busses.truncate(3));
    about(db(&mut rig, 500), 0.0);
    rig.runner.set_show(before);
    about(db(&mut rig, 500), DOWN);
    no_trouble(&mut rig);
}

/// The music is heard only where somebody speaks.
#[test]
fn a_gate_opens_by_the_level_of_its_bus() {
    for on_bus in [false, true] {
        let mut rig = rig(on_bus, vec![gate(SPEECH)], vec![]);
        let silent = |rig: &mut Rig| rig.render(200).iter().all(|sample| *sample == 0.0);
        start(&mut rig, "1");
        rig.run(20);
        assert!(silent(&mut rig), "not a moment of it");
        start(&mut rig, "2");
        about(db(&mut rig, 500), 0.0);
        control(&mut rig, Control::BusMute { bus: "speech".into(), muted: Some(true) });
        // (A block of the engine is a quarter of a second at this rate, and it hears a bus one later.)
        rig.run(500);
        assert!(silent(&mut rig));
        control(&mut rig, Control::BusMute { bus: "speech".into(), muted: Some(false) });
        about(db(&mut rig, 500), 0.0);
        with_cue(&mut rig, "2", Action::StopCue);
        rig.run(500);
        assert!(silent(&mut rig));
        no_trouble(&mut rig);
    }
}

/// Nobody is unheard as a setting names a bus that is not there: from the first moment, and once it is taken out.
#[test]
fn a_gate_without_its_bus_stays_open() {
    for on_bus in [false, true] {
        for bus in ["gone", EffectKind::NO_BUS] {
            let mut rig = rig(on_bus, vec![gate(Some(bus))], vec![]);
            start(&mut rig, "1");
            about(db(&mut rig, 500), 0.0);
            about(db(&mut rig, 1000), 0.0);
        }
        let mut rig = rig(on_bus, vec![gate(SPEECH)], vec![]);
        start(&mut rig, "1");
        rig.run(500);
        let before = rig.runner.show().clone();
        edit_show(&mut rig, |show| show.busses.retain(|bus| bus.id != "speech"));
        about(db(&mut rig, 500), 0.0);
        rig.runner.set_show(before);
        rig.run(500);
        assert!(rig.render(200).iter().all(|sample| *sample == 0.0), "closed again by a silent bus");
        no_trouble(&mut rig);
    }
}

/// The range glides down to silence and back, and a cue that is over with a gate that is closed is over.
#[test]
fn an_effect_cue_closes_a_gate_to_silence() {
    let targets = Targets::Bus { bus: "foyer".into() };
    let Effect { kind, .. } = gate(SPEECH);
    let of = |range_db: f64| {
        let mut kind = kind.clone();
        kind.set_value(EffectValue::Range, range_db);
        Effect::new(kind)
    };
    let cues = vec![
        effect_cue("3", targets.clone(), vec![of(f64::NEG_INFINITY)], 0.4),
        effect_cue("4", targets, vec![of(-10.0)], 0.4),
    ];
    let mut rig = rig(false, vec![of(-10.0)], cues);
    start(&mut rig, "1");
    about(db(&mut rig, 500), -10.0);
    start(&mut rig, "3");
    let half = db(&mut rig, 200);
    assert!((-60.0..-20.0).contains(&half), "{half}");
    rig.run(300);
    assert!(rig.render(100).iter().all(|sample| *sample == 0.0));
    start(&mut rig, "4");
    about(db(&mut rig, 600), -10.0);
    stands_still(&mut rig);
    with_cue(&mut rig, "1", Action::StopCue);
    rig.run(500);
    assert!(rig.runner.is_quiet());
    no_trouble(&mut rig);
}

/// After a start at a time and in another engine.
#[test]
fn it_is_there_after_a_load_and_a_change_of_the_device() {
    let mut rig = rig(false, vec![by(SPEECH)], vec![]);
    start(&mut rig, "2");
    load_at(&mut rig, "1", 5.0, true);
    about(db(&mut rig, 500), DOWN);
    let mut new = rig_with(rig.runner.show().clone(), rig.runner.settings().clone(), 4);
    rig.runner.carry_over(&mut new.runner);
    start(&mut new, "1");
    start(&mut new, "2");
    about(db(&mut new, 600), DOWN);
    no_trouble(&mut new);
}

/// Previews go past the busses, so it hears nothing there: a compressor lowers nothing, a gate stays open.
#[test]
fn in_a_preview_it_hears_nothing() {
    let rig = rig(false, vec![by(SPEECH), by(None), gate(SPEECH), gate(None)], vec![]);
    let sound = rig.runner.preview_sound(rig.runner.show().cues[0].id).unwrap();
    let keys = sound.effects.iter().map(|effect| match effect.settings.kind {
        jq_engine::EffectKind::Compressor { detector, .. } | jq_engine::EffectKind::Gate { detector, .. } => {
            detector.key
        }
        _ => panic!(),
    });
    use jq_engine::Key::{Nothing, Own};
    assert_eq!(keys.collect::<Vec<_>>(), [Nothing, Own, Nothing, Own]);
}

/// A removed bus on which a cue still plays goes on without its side-chain once that is gone as well: the bus that gets
/// the slot is not taken for it.
#[test]
fn a_removed_bus_does_not_go_by_the_next_one_in_a_slot() {
    let mut rig = rig(true, vec![by(SPEECH)], vec![]);
    start(&mut rig, "1");
    rig.run(300);
    // The slot of "speech" is the only one that comes free, so the new bus gets it.
    edit_show(&mut rig, |show| {
        let more = (0..MAX_BUSSES - 4).map(|i| Bus::new(format!("b{i}"), format!("b{i}")));
        show.busses.extend(more);
    });
    rig.run(300);
    edit_show(&mut rig, |show| {
        show.busses.retain(|bus| bus.id != "foyer" && bus.id != "speech");
        show.busses.push(Bus::new("other", "Other"));
        *show.cues[1].kind.busses_mut().unwrap() = vec![send("other", 0.0)];
        // (Else it would go over to the main bus.)
        show.cues.remove(0);
    });
    rig.run(300);
    start(&mut rig, "2");
    about(db(&mut rig, 1000), 0.0);
    no_trouble(&mut rig);
}
