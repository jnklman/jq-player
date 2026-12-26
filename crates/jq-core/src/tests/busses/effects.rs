//! The effects of busses, edited and switched live.

use super::live::{control, reset};
use super::*;

/// Takes the constant files away, at once and without a tail.
fn cut() -> Effect {
    let band = EqBand { shape: BandShape::LowCut, freq: 200.0, ..EqBand::default() };
    Effect::new(EffectKind::Eq(Equalizer { bands: vec![band], ..Equalizer::default() }))
}

fn echoes() -> Effect {
    Effect::new(EffectKind::Delay(Delay { time: 0.1, feedback: 0.8, wet: 1.0, ..Delay::default() }))
}

/// Cue 1 on the main bus and the foyer, which has `effects`.
fn playing(effects: Vec<Effect>) -> Rig {
    let cues = vec![on_busses("1", &[send("main", 0.0), send("foyer", 0.0)])];
    let mut show = show_of(cues, &[("main", 0.0), ("foyer", 0.0)]);
    show.busses[1].effects = effects.into();
    let mut rig = rig_with(show, on_pairs(&[("foyer", 3)]), 4);
    rig.act(Action::Go);
    rig.run(300);
    rig
}

/// Whether the main bus and the foyer are heard.
fn heard(rig: &mut Rig) -> [bool; 2] {
    let levels = levels(rig, 200);
    [levels[0] > -20.0, levels[2] > -20.0]
}

fn switch(rig: &mut Rig, effect: EffectId, off: Option<bool>) {
    control(rig, Control::BusEffectOff { bus: "foyer".into(), effect, off });
}

/// Off, and other than saved: of each effect of the foyer.
fn states(rig: &Rig) -> Vec<(bool, bool)> {
    let busses = rig.runner.state(rig.now()).busses;
    busses[1].effects.iter().map(|effect| (effect.off, effect.differs)).collect()
}

fn save(rig: &mut Rig, change: impl FnOnce(&mut Vec<Effect>)) {
    edit_show(rig, |show| change(&mut show.busses[1].effects));
}

#[test]
fn a_bus_goes_through_its_effects_and_edits_are_heard() {
    let mut rig = playing(vec![cut()]);
    assert_eq!(heard(&mut rig), [true, false]);
    save(&mut rig, |effects| effects[0].off = true);
    assert_eq!(heard(&mut rig), [true, true]);
    save(&mut rig, |effects| effects[0].off = false);
    assert_eq!(heard(&mut rig), [true, false]);
    save(&mut rig, Vec::clear);
    assert_eq!(heard(&mut rig), [true, true]);
    save(&mut rig, |effects| effects.push(cut()));
    assert_eq!(heard(&mut rig), [true, false]);
}

#[test]
fn a_live_switch_lies_over_the_saved_one_until_that_is_edited() {
    let effect = cut();
    let id = effect.id;
    let mut rig = playing(vec![effect, Effect { off: true, ..cut() }]);
    let before = rig.runner.show().clone();
    assert_eq!(states(&rig), [(false, false), (true, false)]);
    switch(&mut rig, id, Some(true));
    assert_eq!(states(&rig), [(true, true), (true, false)]);
    assert_eq!(heard(&mut rig), [true, true]);
    assert_eq!(rig.runner.show(), &before, "never saved");
    switch(&mut rig, id, None);
    assert_eq!((heard(&mut rig), states(&rig)[0]), ([true, false], (false, false)));
    switch(&mut rig, id, None);
    assert_eq!((heard(&mut rig), states(&rig)[0]), ([true, true], (true, true)));

    // Edits of something else leave it, STOP ALL too.
    save(&mut rig, |effects| effects[1].off = false);
    save(&mut rig, |effects| effects.truncate(1));
    edit_show(&mut rig, |show| show.busses[1].level_db = -3.0);
    rig.act(Action::StopAll);
    rig.run(50);
    rig.act(Action::GoCue(before.cues[0].id));
    assert_eq!((heard(&mut rig), states(&rig)), ([true, true], vec![(true, true)]));

    // The saved switch takes its place, also set to what it was.
    save(&mut rig, |effects| effects[0].off = true);
    assert_eq!(states(&rig), [(true, false)]);
    save(&mut rig, |effects| effects[0].off = false);
    assert_eq!((heard(&mut rig), states(&rig)), ([true, false], vec![(false, false)]));
    switch(&mut rig, id, Some(true));
    rig.runner.follow_saved_effect("foyer", id);
    assert_eq!((heard(&mut rig), states(&rig)), ([true, false], vec![(false, false)]));

    // Gone with its effect.
    switch(&mut rig, id, Some(true));
    let undo = rig.runner.show().clone();
    save(&mut rig, Vec::clear);
    rig.runner.set_show(undo);
    assert_eq!(states(&rig), [(false, false)]);
    // What the show does not have is passed over.
    switch(&mut rig, EffectId::new(), Some(true));
    control(&mut rig, Control::BusEffectOff { bus: "gone".into(), effect: id, off: None });
    assert_eq!(states(&rig), [(false, false)]);
}

#[test]
fn resets_take_live_switches_back() {
    let effect = cut();
    let id = effect.id;
    let mut rig = playing(vec![effect]);
    switch(&mut rig, id, Some(true));
    reset(&mut rig, Some("main"));
    assert_eq!(states(&rig), [(true, true)]);
    reset(&mut rig, Some("foyer"));
    assert_eq!((heard(&mut rig), states(&rig)), ([true, false], vec![(false, false)]));
    switch(&mut rig, id, Some(true));
    rig.act(Action::ResetShow);
    assert_eq!(states(&rig), [(false, false)]);
    rig.run(200);
    rig.act(Action::Go);
    rig.run(300);
    assert_eq!(heard(&mut rig), [true, false]);
}

#[test]
fn a_reopened_output_has_the_chains_and_live_switches() {
    let effect = cut();
    let id = effect.id;
    let mut rig = playing(vec![effect, Effect { off: true, ..cut() }]);
    switch(&mut rig, id, Some(true));
    rig.act(Action::StopAll);
    rig.run(50);
    let mut next = rig_with(rig.runner.show().clone(), rig.runner.settings().clone(), 4);
    rig.runner.carry_over(&mut next.runner);
    assert_eq!(states(&next), [(true, true), (true, false)]);
    next.act(Action::GoCue(next.runner.show().cues[0].id));
    next.run(300);
    assert_eq!(heard(&mut next), [true, true]);
    reset(&mut next, None);
    assert_eq!(heard(&mut next), [true, false]);
}

#[test]
fn the_tail_of_a_bus_rings_after_its_cue_but_not_where_another_bus_comes() {
    let ring = |rig: &mut Rig| {
        let id = rig.runner.show().cues[0].id;
        rig.act(Action::StopCue(id));
        rig.run(50);
        let levels = levels(rig, 20);
        [levels[0] > -60.0, levels[2] > -60.0]
    };
    let mut rig = playing(vec![echoes()]);
    assert_eq!(ring(&mut rig), [false, true], "a stop of the cue leaves it");
    rig.act(Action::StopAll);
    rig.run(100);
    assert_eq!(levels(&mut rig, 20), [OFF; 4], "one of all does not");

    let mut rig = playing(vec![echoes()]);
    assert_eq!(ring(&mut rig), [false, true]);
    edit_show(&mut rig, |show| show.busses[1] = Bus::new("stage", "Stage"));
    route(&mut rig, |settings| settings.set_pair("stage", 3));
    rig.run(100);
    assert_eq!(levels(&mut rig, 20), [OFF; 4]);
}

#[test]
fn a_show_is_not_quiet_while_a_bus_rings() {
    let mut rig = playing(vec![echoes()]);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(100);
    // Neither the cue nor a tail of its own is left.
    let state = rig.runner.state(rig.now());
    assert!(state.active.is_empty() && state.tails.is_empty() && rig.runner.is_idle());
    assert!(!rig.runner.is_quiet());
    rig.run(20_000);
    assert!(rig.runner.is_quiet());
}

/// Echoes that would go on for minutes: they are over 30 s after the last sound, also while a cue without one goes to
/// the bus.
#[test]
fn a_bus_falls_silent_at_last() {
    let endless = Delay { time: 0.5, feedback: 0.95, wet: 1.0, ..Delay::default() };
    let mut rig = playing(vec![Effect::new(EffectKind::Delay(endless))]);
    rig.act(Action::StopCue(id_of(&rig, "1")));
    rig.run(24_500);
    assert!(levels(&mut rig, 500)[2] > -60.0);
    rig.run(4500);
    assert!(!rig.runner.is_quiet());
    rig.run(1000);
    assert!(rig.runner.is_quiet());
    assert_eq!(levels(&mut rig, 1000), [OFF; 4]);
}
