//! What an effect cue does beyond moving values: effects that its targets lack, those that come and go with it, and what
//! cannot glide.

use super::effect_cues::{GAIN, about, db, effect_cue, off, set_chain, shelf, stands_still, through, to};
use super::fades::{fading, idle, left, no_trouble, start, with_cue};
use super::live::{control, reset};
use super::sends::all;
use super::*;

fn foyer() -> Targets {
    Targets::BusEffects { bus_effects: "foyer".into() }
}

/// An effect that changes nothing of the constant files.
fn quiet(kind: EffectType) -> Effect {
    let mut effect = Effect::new(EffectKind::new(kind, false));
    match &mut effect.kind {
        EffectKind::Delay(Delay { wet, .. }) | EffectKind::Reverb(Reverb { wet, .. }) => *wet = 0.0,
        EffectKind::Limiter(limiter) => limiter.ceiling_db = 0.0,
        EffectKind::Compressor(compressor) => (compressor.threshold_db, compressor.gain_db) = (0.0, 0.0),
        // As loud as they are they open it.
        EffectKind::Gate(gate) => gate.range_db = -80.0,
        EffectKind::Lofi(lofi) => (lofi.drive, lofi.noise, lofi.crackle) = (0.0, 0.0, 0.0),
        EffectKind::Eq(_) | EffectKind::Stereo(_) => {}
    }
    effect
}

/// What is heard of cue 1 or the foyer: its effects in their order, those added by their names.
fn chain(rig: &Rig, bus: bool) -> Vec<(EffectType, bool, bool)> {
    let named = |saved: &[Effect], states: &[EffectState]| {
        let of = |state: &EffectState| match state.added {
            Some(name) => name.kind,
            None => saved.iter().find(|effect| effect.id == state.id).unwrap().kind.of(),
        };
        states.iter().map(|state| (of(state), !state.off, state.added.is_some())).collect()
    };
    let state = rig.runner.state(rig.now());
    if bus {
        return named(&rig.runner.show().busses[1].effects, &state.busses[1].effects);
    }
    named(rig.runner.show().cues[0].kind.effects().unwrap(), &active_state(rig, "1").unwrap().effects)
}

/// No jump between two frames of the foyer, whose level is constant.
#[track_caller]
fn smooth(heard: &[f32], most: f32) {
    let steps = heard.chunks(4).map(|frame| frame[2]).collect::<Vec<_>>();
    let jump = steps.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f32::max);
    assert!(jump <= most, "a jump of {jump}");
}

/// Blended in by this share, a shelf of `gain` dB.
fn blend(gain: f32, share: f32) -> f64 {
    20.0 * f64::from(1.0 - share * (1.0 - db_to_gain(gain))).log10()
}

fn eq_of(bands: &[(BandShape, f64, f64)]) -> Effect {
    let band = |&(shape, freq, gain_db)| EqBand { shape, freq, gain_db, ..EqBand::default() };
    Effect::new(EffectKind::Eq(Equalizer { bands: bands.iter().map(band).collect(), ..Equalizer::default() }))
}

/// Cue 1 plays into the foyer, one of them through `effects`, and `cues` act on that.
fn playing(bus: bool, effects: Vec<Effect>, cues: Vec<Cue>) -> Rig {
    if !bus {
        return through(effects, cues);
    }
    let mut rig = idle(cues);
    edit_show(&mut rig, |show| show.busses[1].effects = effects.into());
    start(&mut rig, "1");
    rig.run(100);
    rig
}

fn on(bus: bool) -> Targets {
    if bus { foyer() } else { all() }
}

#[test]
fn an_effect_the_target_lacks_is_blended_in_over_the_time() {
    for bus in [false, true] {
        let cues = || vec![effect_cue("2", on(bus), vec![shelf(-12.0)], 1.0)];
        for effects in [vec![], vec![quiet(EffectType::Limiter), quiet(EffectType::Delay)]] {
            let mut rig = playing(bus, effects.clone(), cues());
            let before = rig.runner.show().clone();
            start(&mut rig, "2");
            // It does not jump in with the new chain.
            let heard = rig.render(30);
            smooth(&heard, FILE * 0.01);
            about(db(&mut rig, 20), blend(-12.0, 0.05));
            assert_eq!(fading(&rig), left("2", 0.95));
            for step in 1..=9 {
                about(db(&mut rig, if step == 1 { 50 } else { 100 }), blend(-12.0, step as f32 / 10.0));
            }
            about(db(&mut rig, 200), -12.0);
            assert_eq!(fading(&rig), []);
            assert_eq!(chain(&rig, bus).last(), Some(&(EffectType::Eq, true, true)), "behind the others");
            assert_eq!(rig.runner.show(), &before, "nothing is saved");
            stands_still(&mut rig);
            no_trouble(&mut rig);
        }
    }
}

/// Where it stands in the cue among those that both have.
#[test]
fn what_is_added_stands_where_the_cue_has_it() {
    use EffectType::*;
    let order = |target: &[EffectType], state: &[EffectType]| {
        let of = |kinds: &[EffectType]| kinds.iter().map(|&kind| quiet(kind)).collect::<Vec<_>>();
        let mut rig = playing(true, of(target), vec![effect_cue("2", foyer(), of(state), 0.0)]);
        start(&mut rig, "2");
        rig.run(50);
        no_trouble(&mut rig);
        chain(&rig, true).into_iter().map(|(kind, ..)| kind).collect::<Vec<_>>()
    };
    assert_eq!(order(&[], &[Eq, Compressor]), [Eq, Compressor]);
    assert_eq!(order(&[Compressor], &[Gate, Compressor]), [Gate, Compressor]);
    assert_eq!(order(&[Reverb, Limiter], &[Reverb, Eq]), [Reverb, Eq, Limiter]);
    assert_eq!(order(&[Reverb, Limiter], &[Eq, Delay, Limiter]), [Reverb, Eq, Delay, Limiter]);
    assert_eq!(order(&[Reverb, Limiter], &[Eq]), [Reverb, Limiter, Eq]);
    assert_eq!(order(&[Eq, Limiter], &[Eq, Eq, Limiter]), [Eq, Eq, Limiter]);
}

#[test]
fn a_second_cue_moves_what_the_first_one_added() {
    for bus in [false, true] {
        let hold = |number: &str, state: Vec<Effect>, secs| effect_cue(number, on(bus), state, secs);
        let cues = vec![
            hold("2", vec![shelf(-12.0)], 0.5),
            hold("3", vec![shelf(-4.0)], 0.5),
            hold("4", vec![shelf(-4.0), shelf(-3.0)], 0.1),
            hold("5", vec![off(shelf(0.0))], 0.5),
        ];
        let mut rig = playing(bus, vec![], cues);
        start(&mut rig, "2");
        rig.run(600);
        start(&mut rig, "3");
        about(db(&mut rig, 250), -8.0);
        about(db(&mut rig, 300), -4.0);
        assert_eq!(chain(&rig, bus).len(), 1);
        // A second equalizer is another one.
        start(&mut rig, "4");
        about(db(&mut rig, 200), -7.0);
        assert_eq!(chain(&rig, bus).len(), 2);
        // The same GO again changes nothing, but takes its time.
        start(&mut rig, "4");
        rig.run(20);
        assert_eq!(fading(&rig), left("4", 0.08));
        about(db(&mut rig, 200), -7.0);
        // Off it goes, and is gone once it is.
        start(&mut rig, "5");
        about(db(&mut rig, 250), blend(-4.0, 0.5) - 3.0);
        about(db(&mut rig, 300), -3.0);
        rig.run(20);
        assert_eq!(chain(&rig, bus), [(EffectType::Eq, true, true)]);
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

#[test]
fn a_pause_holds_and_a_stop_leaves_what_is_blended_in() {
    for bus in [false, true] {
        let cues = vec![
            effect_cue("2", on(bus), vec![shelf(-12.0)], 1.0),
            effect_cue("3", on(bus), vec![shelf(-12.0)], 0.4),
        ];
        let mut rig = playing(bus, vec![], cues);
        start(&mut rig, "2");
        rig.run(300);
        with_cue(&mut rig, "2", Action::PauseCue);
        let stands = db(&mut rig, 50);
        about(stands, blend(-12.0, 0.3));
        about(db(&mut rig, 500), stands);
        with_cue(&mut rig, "2", Action::ResumeCue);
        rig.run(200);
        with_cue(&mut rig, "2", Action::StopCue);
        let stands = db(&mut rig, 50);
        about(stands, blend(-12.0, 0.5));
        assert!((db(&mut rig, 1000) - stands).abs() < 1e-3);
        assert_eq!(chain(&rig, bus), [(EffectType::Eq, true, true)]);
        stands_still(&mut rig);
        // Another one takes it from there.
        start(&mut rig, "3");
        about(db(&mut rig, 200), blend(-12.0, 0.75));
        about(db(&mut rig, 250), -12.0);
        no_trouble(&mut rig);
    }
}

#[test]
fn resets_take_out_what_was_added() {
    type Touch = fn(&mut Rig);
    let resets: [(bool, Touch); 4] = [
        (false, |rig| start(rig, "3")),
        (false, |rig| rig.act(Action::ResetShow)),
        (true, |rig| rig.act(Action::ResetShow)),
        (true, |rig| reset(rig, Some("foyer"))),
    ];
    for (i, (bus, touch)) in resets.into_iter().enumerate() {
        for first_ms in [500, 1200] {
            let mut back = Cue::new(CueKind::control(ControlKind::Reset, all()));
            let CueKind::Reset(reset) = &mut back.kind else { panic!() };
            reset.duration = 0.5;
            let back = Cue { number: "3".into(), ..back };
            let state = vec![shelf(-12.0), quiet(EffectType::Limiter)];
            let mut rig = playing(
                bus,
                vec![quiet(EffectType::Limiter)],
                vec![effect_cue("2", on(bus), state, 1.0), back],
            );
            start(&mut rig, "2");
            rig.run(first_ms);
            touch(&mut rig);
            if matches!(i, 1 | 2) {
                // It stops all as well; the bus is as saved for what comes next.
                rig.run(100);
                start(&mut rig, "1");
            } else {
                // (All of it within the short smoothing at most, which is 20 frames here.)
                smooth(&rig.render(100), FILE * 0.08);
            }
            if i == 0 && first_ms == 1200 {
                // The cue takes its time for it.
                assert_eq!(fading(&rig), left("3", 0.4));
                assert!(db(&mut rig, 10) < -3.0);
            }
            rig.run(500);
            about(db(&mut rig, 50), 0.0);
            assert!(chain(&rig, bus).iter().all(|(.., added)| !added), "{i}: {:?}", chain(&rig, bus));
            assert_eq!(fading(&rig), []);
            stands_still(&mut rig);
            no_trouble(&mut rig);
        }
    }
}

/// On its way out it stays with a cue that wants it, and one stopped part-way stays there.
#[test]
fn what_is_on_its_way_out_can_be_kept() {
    let cues = || {
        vec![
            effect_cue("2", foyer(), vec![shelf(-12.0)], 0.1),
            effect_cue("3", foyer(), vec![off(shelf(0.0))], 1.0),
        ]
    };
    for (touch, level) in [
        ((|rig| start(rig, "2")) as fn(&mut Rig), -12.0),
        (|rig| with_cue(rig, "3", Action::StopCue), blend(-12.0, 0.5)),
    ] {
        let mut rig = playing(true, vec![], cues());
        start(&mut rig, "2");
        rig.run(200);
        start(&mut rig, "3");
        rig.run(500);
        touch(&mut rig);
        about(db(&mut rig, 200), level);
        about(db(&mut rig, 1000), level);
        assert_eq!(chain(&rig, true).len(), 1);
        stands_still(&mut rig);
    }
}

#[test]
fn an_edit_of_the_saved_chain_goes_together_with_what_was_added() {
    for bus in [false, true] {
        let mut rig = playing(
            bus,
            vec![quiet(EffectType::Limiter)],
            vec![effect_cue("2", on(bus), vec![shelf(-12.0)], 1.0)],
        );
        let set = |rig: &mut Rig, effects: Vec<Effect>| match bus {
            true => edit_show(rig, |show| show.busses[1].effects = effects.into()),
            false => set_chain(rig, "1", effects),
        };
        start(&mut rig, "2");
        rig.run(500);
        // Others come and go around it, and it moves on.
        let delay = quiet(EffectType::Delay);
        set(&mut rig, vec![delay.clone(), quiet(EffectType::Limiter)]);
        about(db(&mut rig, 100), blend(-12.0, 0.6));
        set(&mut rig, vec![]);
        about(db(&mut rig, 100), blend(-12.0, 0.7));
        rig.run(400);
        about(db(&mut rig, 50), -12.0);
        // One of its own takes its place.
        set(&mut rig, vec![shelf(-3.0)]);
        about(db(&mut rig, 100), -3.0);
        assert!(chain(&rig, bus).iter().all(|(.., added)| !added));
        // Full, there is no room for what was added.
        set(&mut rig, vec![]);
        start(&mut rig, "2");
        rig.run(1100);
        set(&mut rig, vec![quiet(EffectType::Limiter); MAX_EFFECTS].iter().map(Effect::copy).collect());
        about(db(&mut rig, 100), 0.0);
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

#[test]
fn a_full_chain_takes_no_more_and_that_is_told() {
    use EffectType::*;
    let full = |count: usize| (0..count).map(|_| quiet(Limiter)).collect::<Vec<_>>();
    let refused = |rig: &mut Rig| {
        let of = |notice: Notice| match notice {
            Notice::EffectsNotAdded { effects, .. } | Notice::BusEffectsNotAdded { effects, .. } => effects,
            other => panic!("{other:?}"),
        };
        rig.runner.take_notices().into_iter().flat_map(of).collect::<Vec<_>>()
    };
    for bus in [false, true] {
        let cues = || {
            vec![
                effect_cue("2", on(bus), vec![shelf(-12.0), quiet(Delay)], 0.1),
                effect_cue("3", on(bus), vec![quiet(Compressor)], 0.1),
            ]
        };
        let mut rig = playing(bus, full(MAX_EFFECTS), cues());
        start(&mut rig, "2");
        about(db(&mut rig, 200), 0.0);
        assert_eq!(refused(&mut rig), [EffectRef::first(Eq), EffectRef::first(Delay)]);
        assert_eq!(fading(&rig), []);

        let mut rig = playing(bus, full(MAX_EFFECTS - 1), cues());
        start(&mut rig, "2");
        about(db(&mut rig, 200), -12.0);
        assert_eq!(refused(&mut rig), [EffectRef::first(Delay)]);
        start(&mut rig, "3");
        rig.run(200);
        assert_eq!(refused(&mut rig), [EffectRef::first(Compressor)]);
        // One that was switched off by hand gives way.
        let effect = EffectRef::first(Eq);
        let (cue, to) = (id_of(&rig, "1"), EffectTo::On(Some(false)));
        control(
            &mut rig,
            match bus {
                true => Control::BusEffect { bus: "foyer".into(), effect, to, fade: 0.0 },
                false => Control::CueEffect { cue, effect, to, fade: 0.0 },
            },
        );
        about(db(&mut rig, 100), 0.0);
        start(&mut rig, "3");
        rig.run(200);
        assert_eq!(refused(&mut rig), []);
        assert_eq!(chain(&rig, bus).last(), Some(&(Compressor, true, true)));
    }
}

#[test]
fn what_was_added_is_switched_and_moved_by_hand() {
    let mut rig = playing(true, vec![], vec![effect_cue("2", foyer(), vec![shelf(-12.0)], 0.1)]);
    start(&mut rig, "2");
    rig.run(200);
    let state = |rig: &Rig| rig.runner.state(rig.now()).busses[1].effects[0].clone();
    let effect = state(&rig).id;
    assert_eq!(state(&rig).added, Some(EffectRef::first(EffectType::Eq)));
    let switch = |off| Control::BusEffectOff { bus: "foyer".into(), effect, off };
    control(&mut rig, switch(None));
    about(db(&mut rig, 100), 0.0);
    assert!(state(&rig).off && state(&rig).differs);
    control(&mut rig, switch(None));
    about(db(&mut rig, 100), -12.0);
    let to = EffectTo::Value { value: GAIN, to: 4.0, relative: true };
    let effect = EffectRef::first(EffectType::Eq);
    control(&mut rig, Control::BusEffect { bus: "foyer".into(), effect, to, fade: 0.2 });
    about(db(&mut rig, 300), -8.0);
    control(&mut rig, Control::BusReset { bus: None });
    about(db(&mut rig, 100), 0.0);
    assert!(rig.runner.state(rig.now()).busses[1].effects.is_empty());
}

/// It is gone with the voice, but for the next item of a playlist.
#[test]
fn what_was_added_to_a_cue_goes_with_it() {
    let mut rig = through(vec![], vec![effect_cue("2", all(), vec![shelf(-12.0)], 0.1)]);
    start(&mut rig, "2");
    rig.run(200);
    with_cue(&mut rig, "1", Action::StopCue);
    rig.run(50);
    start(&mut rig, "1");
    about(db(&mut rig, 100), 0.0);

    for (state, secs, level) in [(shelf(-10.0), 1.0, -10.0), (off(shelf(0.0)), 1.0, 0.0)] {
        let mut items = playlist("5", &["len1000.wav", "len60000.wav"], 0.1, false);
        *items.kind.busses_mut().unwrap() = vec![send("foyer", 0.0)];
        let first = effect_cue("2", all(), vec![shelf(-10.0)], 0.1);
        let mut rig = idle(vec![items, first, effect_cue("3", all(), vec![state], secs)]);
        start(&mut rig, "5");
        rig.run(100);
        start(&mut rig, "2");
        rig.run(600);
        about(db(&mut rig, 50), -10.0);
        // The next item begins on the way.
        start(&mut rig, "3");
        rig.run(700);
        about(db(&mut rig, 50), level);
        let added = active_state(&rig, "5").unwrap().effects.len();
        assert_eq!(added, usize::from(level != 0.0));
        stands_still(&mut rig);
        no_trouble(&mut rig);
    }
}

#[test]
fn several_targets_get_what_each_lacks() {
    let mut second = on_busses("2", &[send("main", 0.0)]);
    second.others = None;
    let mut rig = through(vec![shelf(0.0)], vec![second, effect_cue("3", all(), vec![shelf(-6.0)], 0.2)]);
    edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
    start(&mut rig, "2");
    start(&mut rig, "3");
    about(db(&mut rig, 300), -6.0);
    let added = |number: &str| active_state(&rig, number).unwrap().effects[0].added.is_some();
    assert_eq!((added("1"), added("2")), (false, true));
    // "Previous" is a target as any other.
    let previous = Targets::Previous(PreviousKeyword::Previous);
    let mut rig = through(vec![], vec![effect_cue("2", previous, vec![shelf(-6.0)], 0.2)]);
    start(&mut rig, "2");
    about(db(&mut rig, 300), -6.0);
}

#[test]
fn an_added_reverb_needs_room_and_holds_up_no_go() {
    let reverb = || Effect::new(EffectKind::new(EffectType::Reverb, false));
    let cues = vec![sound("1", "len60000.wav"), sound("2", "len60000.wav")];
    let fx = |number: &str, cue: &Cue| effect_cue(number, Targets::Cues(vec![cue.id]), vec![reverb()], 0.2);
    let more = [fx("3", &cues[0]), fx("4", &cues[1])];
    let mut rig = Rig::on(Show { cues: cues.into_iter().chain(more).collect(), ..Show::default() }, 0.15);
    start(&mut rig, "1");
    start(&mut rig, "2");
    start(&mut rig, "3");
    rig.run(250);
    assert_eq!(rig.runner.take_notices(), []);
    start(&mut rig, "4");
    rig.run(20);
    let state = active_state(&rig, "2").unwrap().effects.remove(0);
    assert_eq!((state.off, state.share), (false, 0.0));
    let told = rig.runner.take_notices();
    assert!(matches!(told[..], [Notice::TooManyReverbs { .. }]), "{told:?}");
}

/// The shapes are there at once (smoothly), but a band sets in where it changes nothing.
#[test]
fn bands_of_another_kind_glide_in_from_where_they_change_nothing() {
    use BandShape::*;
    let flat = || eq_of(&[(LowShelf, 200.0, 0.0), (Bell, 5000.0, 0.0)]);
    // More bands, and a cut in place of a shelf: at 0 Hz the constant files hear only the shelf.
    let telephone = eq_of(&[(HighCut, 3000.0, 0.0), (LowShelf, 200.0, -6.0), (LowShelf, 200.0, -6.0)]);
    for bus in [false, true] {
        let cues = vec![
            effect_cue("2", on(bus), vec![telephone.clone()], 1.0),
            effect_cue("3", on(bus), vec![flat()], 1.0),
            effect_cue("4", on(bus), vec![eq_of(&[(LowCut, 300.0, 0.0)])], 1.0),
        ];
        let mut rig = playing(bus, vec![flat()], cues);
        let bands = |rig: &Rig| {
            let state = rig.runner.state(rig.now());
            let state = if bus { &state.busses[1].effects } else { &state.active[0].effects };
            match state.first().and_then(|state| state.kind.clone()) {
                Some(EffectKind::Eq(eq)) => eq.bands.len(),
                _ => 0,
            }
        };
        start(&mut rig, "2");
        // (A cut at half the low rate of these tests rings a little.)
        smooth(&rig.render(100), FILE * 0.03);
        assert_eq!(bands(&rig), 3);
        // Bands 2 and 3 are on their way from 0 dB.
        about(db(&mut rig, 400), -6.0);
        about(db(&mut rig, 550), -12.0);
        stands_still(&mut rig);
        // Back: the second is another shape at once, the third goes to nothing, and then it is gone.
        start(&mut rig, "3");
        smooth(&rig.render(100), FILE * 0.03);
        about(db(&mut rig, 400), -3.0);
        assert_eq!(bands(&rig), 3);
        about(db(&mut rig, 600), 0.0);
        assert_eq!(bands(&rig), 0, "as saved");
        stands_still(&mut rig);
        // A low cut comes up from below what is heard: what is at 0 Hz fades at once, but without a click.
        start(&mut rig, "4");
        smooth(&rig.render(100), FILE * 0.1);
        rig.run(1000);
        assert_eq!(bands(&rig), 1);
        no_trouble(&mut rig);
    }
}

/// Both sides of cue 1 or the foyer as they are heard, of its files, which have the same on both.
fn sides(rig: &mut Rig) -> [f32; 2] {
    let heard = rig.render(20);
    [2, 3].map(|side| heard[heard.len() - 4 + side] / FILE)
}

/// A side and its inverse cancel halfway, so what is chosen is there within a moment, however slowly the cue brings the
/// effect in or takes it away; the width takes the cue's time.
#[test]
fn a_stereo_that_inverts_never_stands_where_the_sides_cancel() {
    let stereo = |width, invert_left| {
        Effect::new(EffectKind::Stereo(Stereo { width, invert_left, ..Stereo::default() }))
    };
    let near = |heard: [f32; 2], want: [f32; 2]| {
        let close = heard.iter().zip(want).all(|(heard, want)| (heard - want).abs() < 0.05);
        assert!(close, "{heard:?}, {want:?}");
    };
    for bus in [false, true] {
        // One the target lacks, one that is off there, and one that is on with other choices.
        for saved in [vec![], vec![off(stereo(1.0, true))], vec![stereo(1.0, false)]] {
            let cues = vec![
                effect_cue("2", on(bus), vec![stereo(1.0, true)], 2.0),
                effect_cue("3", on(bus), vec![off(stereo(1.0, true))], 2.0),
                effect_cue("4", on(bus), vec![stereo(0.0, true)], 2.0),
            ];
            let mut rig = playing(bus, saved, cues);
            near(sides(&mut rig), [1.0; 2]);
            start(&mut rig, "2");
            rig.run(100);
            near(sides(&mut rig), [-1.0, 1.0]);
            rig.run(1000);
            near(sides(&mut rig), [-1.0, 1.0]);
            rig.run(1000);
            stands_still(&mut rig);
            // The sides are each other's inverse: in mono nothing is left.
            start(&mut rig, "4");
            rig.run(980);
            near(sides(&mut rig), [-0.5, 0.5]);
            rig.run(1100);
            near(sides(&mut rig), [0.0; 2]);
            start(&mut rig, "2");
            rig.run(2100);
            start(&mut rig, "3");
            rig.run(100);
            near(sides(&mut rig), [1.0; 2]);
            rig.run(2000);
            near(sides(&mut rig), [1.0; 2]);
            stands_still(&mut rig);
            no_trouble(&mut rig);
        }
    }
}

/// What was stopped on the way keeps the bands it had there.
#[test]
fn a_stop_on_the_way_keeps_the_bands_that_were_to_go() {
    use BandShape::*;
    let two = eq_of(&[(LowShelf, 200.0, -4.0), (LowShelf, 200.0, -8.0)]);
    let one = effect_cue("2", foyer(), vec![shelf(-4.0)], 1.0);
    let mut rig = playing(true, vec![two], vec![one, effect_cue("3", foyer(), vec![shelf(0.0)], 0.2)]);
    start(&mut rig, "2");
    rig.run(500);
    with_cue(&mut rig, "2", Action::StopCue);
    about(db(&mut rig, 100), -8.0);
    about(db(&mut rig, 1000), -8.0);
    stands_still(&mut rig);
    start(&mut rig, "3");
    about(db(&mut rig, 300), 0.0);
    stands_still(&mut rig);
    control(&mut rig, Control::BusReset { bus: None });
    about(db(&mut rig, 100), -12.0);
    no_trouble(&mut rig);
}

/// A chain that is swapped in the middle of a sound, by effects that come in with echoes: the sound itself goes on.
#[test]
fn nothing_dips_or_clicks_where_effects_come_in() {
    use EffectType::*;
    let state: Vec<Effect> = [Eq, Compressor, Gate, Delay, Reverb, Limiter, Lofi, Stereo].map(quiet).to_vec();
    for bus in [false, true] {
        for secs in [0.0, 0.5] {
            let cues = vec![
                effect_cue("2", on(bus), state.clone(), secs),
                effect_cue("3", on(bus), state.iter().cloned().map(off).collect(), secs),
            ];
            let mut rig = playing(bus, vec![quiet(Eq)], cues);
            for number in ["2", "3", "2"] {
                start(&mut rig, number);
                let heard = rig.render(700);
                smooth(&heard, FILE * 0.01);
                let levels = heard.chunks(4).map(|frame| frame[2] / FILE);
                let (min, max) =
                    levels.fold((f32::MAX, 0.0f32), |(min, max), level| (min.min(level), max.max(level)));
                assert!(min > 0.89 && max < 1.12, "{number}, {secs} s: {min} to {max}");
            }
            no_trouble(&mut rig);
        }
    }
}

/// Loads and starts at a time in the middle of an effect that comes in.
#[test]
fn a_load_has_what_is_added_on_the_way() {
    for bus in [false, true] {
        for begin in [true, false] {
            for (secs, share) in [(0.5, 0.0), (1.4, 0.4), (2.5, 1.0)] {
                let first =
                    with_follow(on_busses("5", &[send("foyer", 0.0)]), FollowWhen::After { secs: 1.0 });
                let last = effect_cue("6", on(bus), vec![shelf(-12.0)], 1.0);
                let mut rig = idle(vec![first, last]);
                load_at(&mut rig, "5", secs, begin);
                if !begin {
                    rig.run(200);
                    assert!(rig.runner.state(rig.now()).busses[1].effects.is_empty(), "not before it plays");
                    rig.act(Action::Go);
                    rig.run(20);
                }
                let part_way = if share == 0.4 { 0.05 } else { 0.0 };
                about(db(&mut rig, 30), blend(-12.0, share + part_way));
                rig.run(1700);
                about(db(&mut rig, 50), -12.0);
                stands_still(&mut rig);
                no_trouble(&mut rig);
            }
        }
    }
    // On a bus that sounds it comes smoothly, and is reset with it.
    let first = with_follow(on_busses("5", &[send("main", 0.0)]), FollowWhen::After { secs: 1.0 });
    let mut rig = playing(true, vec![], vec![first, effect_cue("6", foyer(), vec![shelf(-12.0)], 1.0)]);
    edit_show(&mut rig, |show| show.cues.iter_mut().for_each(|cue| cue.others = None));
    load_at(&mut rig, "5", 2.5, false);
    with_cue(&mut rig, "5", Action::ResumeCue);
    smooth(&rig.render(100), FILE * 0.08);
    about(db(&mut rig, 50), -12.0);
    reset(&mut rig, None);
    about(db(&mut rig, 100), 0.0);
}

#[test]
fn a_reopened_device_has_what_was_added() {
    let mut old = playing(true, vec![], vec![effect_cue("2", foyer(), vec![shelf(-12.0)], 1.0)]);
    start(&mut old, "2");
    old.run(400);
    let mut new = rig_with(old.runner.show().clone(), old.runner.settings().clone(), 4);
    old.runner.carry_over(&mut new.runner);
    start(&mut new, "1");
    about(db(&mut new, 100), blend(-12.0, 0.5));
    about(db(&mut new, 600), -12.0);
    stands_still(&mut new);
}

/// The reductions and pictures of an added compressor are its own.
#[test]
fn an_added_effect_has_its_meter_and_can_be_looked_at() {
    let hard = Compressor { threshold_db: -60.0, ratio: 20.0, knee_db: 0.0, ..Compressor::default() };
    for bus in [false, true] {
        let hard = Effect::new(EffectKind::Compressor(hard.clone()));
        let mut rig = playing(bus, vec![], vec![effect_cue("2", on(bus), vec![hard], 0.1)]);
        start(&mut rig, "2");
        rig.run(300);
        let state = rig.runner.state(rig.now());
        let of = match bus {
            true => MeterOf::BusEffect("foyer".into(), state.busses[1].effects[0].id),
            false => MeterOf::CueEffect(state.active[0].cue, state.active[0].effects[0].id),
        };
        rig.runner.take_meters();
        rig.runner.watch_effects(std::slice::from_ref(&of));
        rig.run(200);
        let meters = rig.runner.take_meters();
        assert!(meters.iter().any(|meter| meter.of == of && meter.left > 3.0), "{meters:?}");
        assert_eq!(rig.runner.take_taps().len(), 1);
        // Gone, it shows nothing more.
        rig.act(Action::ResetShow);
        rig.run(200);
        assert!(rig.runner.take_meters().iter().all(|meter| meter.of != of || meter.left == 0.0));
    }
}

/// `to` of the neighbouring file adds as well, in time with a level: one cue after the other.
#[test]
fn what_follows_comes_when_it_is_blended_in() {
    let next = with_follow(to("2", -6.0, 0.5), FollowWhen::End);
    let mut rig = through(vec![], vec![next, sound("3", "len60000.wav")]);
    start(&mut rig, "2");
    rig.run(450);
    assert_eq!(rig.active(), ["1"]);
    rig.run(100);
    assert_eq!(rig.active().len(), 2);
}
