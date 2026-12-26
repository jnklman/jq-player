//! Commands about effects: of cues, of busses, and what effect cues do to them.

use jq_show::{
    ChainRef, Effect, EffectKind, EffectRef, EffectType, EffectValue, MAX_EFFECTS, Stereo, StereoSource,
};

use super::*;
use crate::osc;
use crate::runner::EffectTo;

fn library_chain(library: &str, name: &str, kinds: &[EffectType]) -> LibraryChain {
    let effects = kinds.iter().map(|kind| Effect::new(EffectKind::new(*kind, false))).collect();
    let (preset, name) = (name.to_lowercase(), name.into());
    let chain =
        ChainRef { library: uuid::Uuid::from_u128(1), preset, revision: 1, name, declined: None, effects };
    LibraryChain { library: library.into(), chain }
}

/// "Cave" in two libraries, "Radio play" in one.
pub(super) fn with_chains() -> Now {
    use EffectType::{Eq, Limiter, Reverb};
    let chains = vec![
        library_chain("House", "Cave", &[Reverb]),
        library_chain("Mine", "Cave", &[Eq, Reverb]),
        library_chain("Mine", "Radio play", &[Eq, Limiter]),
    ];
    Now { chains, ..with_scene() }
}

fn kinds(effects: &[Effect]) -> Vec<EffectType> {
    effects.iter().map(|effect| effect.kind.of()).collect()
}

fn effects_of<'a>(show: &'a Show, number: &str) -> &'a [Effect] {
    numbered(show, number).kind.effects().unwrap()
}

/// What `line` makes of `field`, of which it says something.
fn becomes(show: &Show, line: &str) -> Given {
    let plan = with_chains().check(show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
    plan.changes[0].to.clone().unwrap()
}

#[test]
fn chains_are_put_together_and_taken_apart() {
    use EffectType::{Compressor, Delay, Eq, Limiter, Reverb};
    let mut show = all_types();
    for (line, are) in [
        ("set effects eq + reverb", &[Eq, Reverb][..]),
        ("add effects reverb + limiter", &[Eq, Reverb, Reverb, Limiter]),
        ("remove effects reverb 2 + eq", &[Reverb, Limiter]),
        ("remove effects compressor + limiter", &[Reverb]),
        ("set effects none", &[]),
        ("add effects delay", &[Delay]),
        ("set effects compressor", &[Compressor]),
    ] {
        done(&mut show, &format!("cue sound {line}")).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert_eq!(kinds(effects_of(&show, "sound")), are, "{line}");
    }
    // The ready-made ones and those of the libraries, by their names.
    for (_, key) in READY {
        let word = key.replace('_', "-");
        let ready = jq_show::EFFECT_PRESETS.iter().find(|preset| preset.key == *key).expect(key);
        let Given::Effects(effects) = becomes(&show, &format!("cue sound set effects {word}")) else {
            panic!("{word}")
        };
        assert_eq!(kinds(&effects), kinds(&ready.effects(false)));
    }
    assert_eq!(READY.len(), jq_show::EFFECT_PRESETS.len());
    let chain = |line: &str| match becomes(&show, line) {
        Given::Effects(effects) => kinds(&effects),
        other => panic!("{line}: {other:?}"),
    };
    assert_eq!(chain("cue sound set effects 'radio PLAY' + delay"), [Eq, Limiter, Delay]);
    assert_eq!(chain("cue sound add effects 'mine/cave'"), [Compressor, Eq, Reverb]);
    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    let several = Problem::SeveralChains { name: "Cave".into(), typed: "House/Cave".into() };
    assert_eq!(wrong("cue sound set effects 'cave'"), several);
    assert_eq!(wrong("cue sound set effects 'Hall'"), Problem::NoChain { name: "Hall".into() });
    assert_eq!(wrong("cue sound remove effects reverb"), Problem::NotAmong { field: Field::Effects });
    assert_eq!(wrong("cue wait set effects eq"), Problem::NoneHas { field: Field::Effects });
    let many = ["eq"; MAX_EFFECTS].join(" + ");
    assert_eq!(wrong(&format!("cue sound add effects {many}")), Problem::TooManyEffects { max: MAX_EFFECTS });
    assert!(matches!(wrong("cue sound remove effects 'Cave'"), Problem::Value { .. }));
    assert_eq!(playing().check(&show, "cue sound add effects eq"), Err(Problem::ShowMode));
}

/// What stays of a chain that is set anew goes on sounding, so it stays the same effect.
#[test]
fn a_chain_set_again_keeps_its_effects() {
    let mut show = all_types();
    done(&mut show, "cue sound set effects eq + reverb").unwrap();
    let before: Vec<_> = effects_of(&show, "sound").iter().map(|effect| effect.id).collect();
    done(&mut show, "cue sound set effects eq + reverb + limiter").unwrap();
    let after: Vec<_> = effects_of(&show, "sound").iter().map(|effect| effect.id).collect();
    assert_eq!(after[..2], before);
    // Two cues get effects of their own.
    done(&mut show, "cue sound + list set effects reverb").unwrap();
    assert_ne!(effects_of(&show, "sound")[0].id, effects_of(&show, "list")[0].id);
}

#[test]
fn a_chain_of_a_library_is_noted_as_from_there() {
    let mut show = all_types();
    let set = |show: &Show| {
        let line = "cue sound set effects limiter + 'Radio play'";
        let plan = with_chains().check(show, line).unwrap();
        let Some(Edit::Set(settings)) = &plan.edit else { panic!() };
        settings[0].on(numbered(show, "sound"), show, &|_, _| None).unwrap()
    };
    let once = set(&show);
    let chain = once.kind.chain().unwrap();
    assert_eq!((chain.len(), chain.presets().len(), chain.is_changed(0)), (3, 1, false));
    // Set again, its effects stay the same ones.
    *show.cue_mut(once.id).unwrap() = once.clone();
    assert_eq!(set(&show), once);
}

#[test]
fn parts_of_effects_are_set_by_their_names() {
    let mut show = all_types();
    done(&mut show, "cue sound + list set effects eq + reverb + reverb + delay + lofi").unwrap();
    let value = |show: &Show, at: usize, value| effects_of(show, "sound")[at].kind.value(value).unwrap();
    for (line, at, of, is) in [
        ("reverb wet 40", 1, EffectValue::Wet, 0.4),
        ("reverb 2 decay 4", 2, EffectValue::Decay, 4.0),
        ("reverb 2 decay by -1.5", 2, EffectValue::Decay, 2.5),
        ("reverb 2 predelay 50ms", 2, EffectValue::PreDelay, 0.05),
        ("eq band 2 gain -3 dB", 0, EffectValue::BandGain { band: 2 }, -3.0),
        ("eq band 2 freq 2.5k", 0, EffectValue::BandFreq { band: 2 }, 2500.0),
        ("eq 1 band 2 frequency 800 Hz", 0, EffectValue::BandFreq { band: 2 }, 800.0),
        ("eq band 2 q 2", 0, EffectValue::BandQ { band: 2 }, 2.0),
        ("eq dry 25", 0, EffectValue::Dry, 0.25),
        ("delay time 350ms", 3, EffectValue::Time, 0.35),
        ("delay feedback by 5", 3, EffectValue::Feedback, f64::NAN),
        ("lofi bit-depth 8 bit", 4, EffectValue::BitDepth, 8.0),
        ("lofi bits by -2", 4, EffectValue::BitDepth, 6.0),
        ("lofi sample-rate 8k", 4, EffectValue::SampleRate, 8000.0),
    ] {
        let before = value(&show, at, of);
        done(&mut show, &format!("cue sound + wait set {line}"))
            .unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        let is = if is.is_nan() { before + 0.05 } else { is };
        assert!((value(&show, at, of) - is).abs() < 1e-9, "{line}: {}", value(&show, at, of));
    }
    let sound = |show: &Show| effects_of(show, "sound").to_vec();
    done(&mut show, "cue sound set reverb off and eq band 1 off and eq band 1 shape bell").unwrap();
    done(&mut show, "cue sound set eq band 1 slope 24 and eq band 2 shape notch").unwrap();
    done(&mut show, "cue sound set delay ping-pong on and reverb 2 toggle").unwrap();
    let after = sound(&show);
    assert!(!after[0].off && after[1].off && after[2].off);
    let (EffectKind::Eq(eq), EffectKind::Delay(delay)) = (&after[0].kind, &after[3].kind) else { panic!() };
    assert!(eq.bands[0].off && eq.bands[0].shape == jq_show::BandShape::Bell && delay.ping_pong);
    assert_eq!((eq.bands[0].slope, eq.bands[1].shape), (jq_show::Slope::Db24, jq_show::BandShape::Notch));
    // Several are made alike.
    done(&mut show, "cue sound + list set reverb toggle").unwrap();
    assert!(!sound(&show)[1].off && !effects_of(&show, "list")[1].off);
    // An effect cue beside them, whose own effects the line is not for, has no say in it.
    done(&mut show, "cue fx set effects reverb").unwrap();
    done(&mut show, "cue fx set reverb off").unwrap();
    done(&mut show, "cue sound + fx set reverb toggle").unwrap();
    assert!(sound(&show)[1].off);

    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    let part = |kind, part| Field::Effect(EffectRef::first(kind), part);
    let wet = part(EffectType::Reverb, EffectPart::Value(EffectValue::Wet));
    assert_eq!(wrong("cue sound set reverb wet 140"), Problem::Bounds { field: wet, min: 0.0, max: 100.0 });
    assert!(matches!(wrong("cue sound set reverb 3 on"), Problem::NoneHas { .. }));
    assert!(matches!(wrong("cue sound set limiter on"), Problem::NoneHas { .. }));
    assert!(matches!(wrong("cue sound set eq band 9 gain 1"), Problem::Value { .. }));
    assert!(matches!(wrong("cue sound set eq band 1 slope 20"), Problem::Value { .. }));
    assert!(matches!(wrong("cue sound set reverb ratio 3"), Problem::Value { .. }));
    assert_eq!(
        wrong("cue sound set reverb none"),
        Problem::CannotBe { field: part(EffectType::Reverb, EffectPart::Whole) }
    );
    assert_eq!(wrong("cue sound set reverb wet 4 and reverb wet 5"), Problem::Twice { name: "wet" });
}

/// Its width is a value like any other; what is chosen is so in the show, never where it plays.
#[test]
fn a_stereo_is_set_by_its_choices_and_its_width() {
    let mut show = all_types();
    done(&mut show, "cue sound + list set effects stereo + eq").unwrap();
    let of = |show: &Show| match effects_of(show, "sound")[0].kind {
        EffectKind::Stereo(stereo) => stereo,
        _ => panic!(),
    };
    done(&mut show, "cue sound set stereo width 150 and stereo source left and stereo swap on").unwrap();
    done(&mut show, "cue sound set stereo invert-left on and stereo invertright toggle").unwrap();
    let source = StereoSource::Left;
    let set = Stereo { source, swap: true, invert_left: true, invert_right: true, width: 1.5 };
    assert_eq!(of(&show), set);
    done(&mut show, "cue sound set stereo source both and stereo width by -50 and stereo swap off").unwrap();
    assert_eq!(of(&show), Stereo { source: StereoSource::Both, swap: false, width: 1.0, ..set });
    // Of a band it is another word for its Q.
    done(&mut show, "cue sound set eq band 2 width 3").unwrap();
    assert_eq!(effects_of(&show, "sound")[1].kind.value(EffectValue::BandQ { band: 2 }), Some(3.0));
    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    assert!(matches!(wrong("cue sound set stereo width 210"), Problem::Bounds { min: 0.0, max: 200.0, .. }));
    assert!(matches!(wrong("cue sound set stereo source middle"), Problem::Value { .. }));
    assert!(matches!(wrong("cue sound set stereo wet 50"), Problem::Value { .. }));
    let at = show.cues.iter().position(|cue| cue.number == "sound").unwrap();
    let play = Now { running: vec![at], ..Now::default() };
    let plan = play.check(&show, "cue sound live stereo width 0 over 2").unwrap();
    assert_eq!(plan.incoming, play.check(&show, "/cue/sound/stereo/width 0 2").unwrap().incoming);
    assert!(play.check(&show, "cue sound live stereo swap on").is_err(), "as shapes and the like");
}

/// A bus by its name, or `none` for its own signal; only in the show, never where it plays.
#[test]
fn a_side_chain_is_a_bus_or_none() {
    let mut show = all_types();
    done(&mut show, "cue sound + list set effects compressor").unwrap();
    done(&mut show, "bus 'Foyer' set effects compressor").unwrap();
    let of = |effects: &[Effect]| effects[0].kind.side_chain().map(String::from);
    let bus = |show: &Show| of(&show.busses.iter().find(|bus| bus.id == "o2").unwrap().effects);
    done(&mut show, "cue sound + list set compressor side-chain 'foyer' and compressor low-cut 100").unwrap();
    assert_eq!(of(effects_of(&show, "sound")).as_deref(), Some("o2"));
    assert_eq!(of(effects_of(&show, "list")).as_deref(), Some("o2"));
    let named = Given::Named { id: "o2".into(), name: "Foyer".into() };
    assert_eq!(becomes(&show, "cue sound set compressor sidechain 'Foyer'"), named);
    done(&mut show, "cue sound set compressor side-chain none").unwrap();
    assert_eq!(of(effects_of(&show, "sound")), None);
    done(&mut show, "bus 'Foyer' set compressor side-chain 'Main'").unwrap();
    assert_eq!(bus(&show).as_deref(), Some("main"));
    done(&mut show, "bus 'Foyer' set compressor side-chain none").unwrap();
    assert_eq!(bus(&show), None);

    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    assert_eq!(wrong("cue sound set compressor side-chain 'Hall'"), Problem::NoBus { name: "Hall".into() });
    assert_eq!(wrong("cue sound set compressor side-chain on"), Problem::Quotes { word: "on".into() });
    assert!(matches!(wrong("cue sound set limiter side-chain 'Foyer'"), Problem::Value { .. }));
    assert!(matches!(wrong("cue sound live compressor side-chain 'Foyer'"), Problem::Value { .. }));
}

/// A gate's range ends in silence, which has the word a level has for it.
#[test]
fn a_range_goes_down_to_silence() {
    let mut show = all_types();
    done(&mut show, "cue sound + list set effects gate").unwrap();
    let range = |show: &Show| effects_of(show, "sound")[0].kind.value(EffectValue::Range).unwrap();
    let silence = Given::Number(f64::NEG_INFINITY);
    for line in ["-inf", "-80"] {
        done(&mut show, "cue sound set gate range -20").unwrap();
        assert_eq!(becomes(&show, &format!("cue sound set gate range {line}")), silence);
        done(&mut show, &format!("cue sound set gate range {line}")).unwrap();
        assert_eq!(range(&show), -80.0);
    }
    done(&mut show, "cue sound set gate range by 10").unwrap();
    assert_eq!(range(&show), -70.0);
    done(&mut show, "cue sound set gate hold 0.5 and gate threshold -30").unwrap();
    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    assert!(matches!(wrong("cue sound set gate range -90"), Problem::Bounds { min: -80.0, max: 0.0, .. }));
    assert!(matches!(wrong("cue sound set gate attack 0.0002"), Problem::Bounds { min: 0.0005, .. }));
    assert!(with_chains().check(&show, "cue sound set gate threshold -inf").is_err());
    assert!(with_chains().check(&show, "cue sound set gate ratio 4").is_err());
}

#[test]
fn effects_of_busses_are_set_with_their_level_in_one_step() {
    use EffectType::{Eq, Reverb};
    let mut show = all_types();
    done(&mut show, "bus 'Foyer' add effects eq + reverb").unwrap();
    let foyer = |show: &Show| show.busses.iter().find(|bus| bus.id == "o2").unwrap().clone();
    assert_eq!(kinds(&foyer(&show).effects), [Eq, Reverb]);
    let plan = done(&mut show, "bus 'Foyer' set reverb decay 4 and eq off and volume -6").unwrap();
    assert!(matches!(plan.edit, Some(Edit::Bus { level_db: Some(_), effects: Some(_), .. })));
    let bus = foyer(&show);
    assert_eq!((bus.level_db, bus.effects[0].off), (-6.0, true));
    assert_eq!(bus.effects[1].kind.value(EffectValue::Decay), Some(4.0));
    done(&mut show, "bus 'Foyer' set eq toggle").unwrap();
    assert!(!foyer(&show).effects[0].off);
    done(&mut show, "bus 'Foyer' remove effects eq").unwrap();
    assert_eq!(kinds(&foyer(&show).effects), [Reverb]);
    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    let eq = Field::Effect(EffectRef::first(Eq), EffectPart::Whole);
    assert_eq!(wrong("bus 'Foyer' set eq on"), Problem::BusHasNot { field: eq });
    assert_eq!(wrong("bus 'Foyer' live eq on"), Problem::BusHasNot { field: eq });
    assert_eq!(wrong("bus 'Main' remove effects eq"), Problem::NotAmong { field: Field::Effects });
    done(&mut show, "bus 'Foyer' set effects none").unwrap();
    assert!(foyer(&show).effects.is_empty());
}

/// What plays is moved as over OSC; in show mode the effects of a bus are only switched.
#[test]
fn effects_that_play_are_moved_as_over_osc() {
    let mut show = all_types();
    done(&mut show, "cue sound set effects reverb + eq").unwrap();
    done(&mut show, "bus 'Main' set effects reverb").unwrap();
    let at = show.cues.iter().position(|cue| cue.number == "sound").unwrap();
    let play = Now { running: vec![at], ..Now::default() };
    let edit = Now { running: vec![at], ..editing() };
    for (line, osc) in [
        ("cue sound live reverb off", "/cue/sound/reverb 0"),
        ("cue sound live reverb toggle", "/cue/sound/reverb/toggle"),
        ("cue sound live reverb wet 40 over 2", "/cue/sound/reverb/wet 40 2"),
        ("cue sound live reverb wet by 10", "/cue/sound/reverb/wet/+ 10"),
        ("cue sound live eq band 2 gain -3", "/cue/sound/eq/band/2/gain -3"),
        ("bus 'Main' live reverb off", "/bus/main/reverb 0"),
        ("bus 'Main' live reverb decay 4 over 3", "/bus/main/reverb/decay 4 3"),
        ("bus 'Main' live reverb wet by -5", "/bus/main/reverb/wet/- 5"),
    ] {
        let plan = edit.check(&show, line).unwrap_or_else(|problem| panic!("{line}: {problem:?}"));
        assert_eq!(plan.incoming, edit.check(&show, osc).unwrap().incoming, "{line}");
        assert!(!plan.edits && !plan.incoming.is_empty(), "{line}");
        for line in [line, osc] {
            assert_eq!(play.check(&show, line).unwrap().incoming, plan.incoming, "in show mode: {line}");
        }
    }
    for line in [
        "cue sound live reverb none",
        "cue sound live eq band 2 off",
        "cue sound live eq band 1 shape bell",
        "cue sound live eq band 1 slope 24",
    ] {
        assert!(play.check(&show, line).is_err(), "{line}");
    }
    let plan = play.check(&show, "cue sound live reverb wet 40 and volume -6 over 2").unwrap();
    assert_eq!(plan.incoming.len(), 2);
    let osc::Incoming::Control(Control::CueEffect { to, fade, .. }) = &plan.incoming[0] else { panic!() };
    assert_eq!(*to, EffectTo::Value { value: EffectValue::Wet, to: 0.4, relative: false });
    assert_eq!(*fade, 2.0);
    assert!(play.check(&show, "cue sound live limiter off").is_err(), "it has none");
}

/// An effect cue holds a state, whose effects are set as those of a cue; what it leaves alone is `none`.
#[test]
fn effect_cues_hold_a_state() {
    use EffectType::{Delay, Eq, Limiter, Reverb};
    let mut show = all_types();
    done(&mut show, "cue sound + list set effects reverb + eq").unwrap();
    done(&mut show, "cue sound set reverb decay 5").unwrap();
    // Its first targets fill it, later ones leave it as it is.
    done(&mut show, "cue fx set targets cue sound and duration 3 and curve s-curve").unwrap();
    done(&mut show, "cue fx set reverb wet 40 and eq band 2 gain -6 and eq band 1 shape low-cut").unwrap();
    let held = |show: &Show| match &numbered(show, "fx").kind {
        CueKind::Effect(effect) => effect.clone(),
        other => panic!("{other:?}"),
    };
    let cue = held(&show);
    assert_eq!((cue.duration, kinds(&cue.chain)), (3.0, vec![Reverb, Eq]));
    let value = |show: &Show, at: usize, value| held(show).chain[at].kind.value(value).unwrap();
    assert_eq!((value(&show, 0, EffectValue::Wet), value(&show, 0, EffectValue::Decay)), (0.4, 5.0));
    assert_eq!(value(&show, 1, EffectValue::BandGain { band: 2 }), -6.0);
    done(&mut show, "cue fx set targets cue list").unwrap();
    assert_eq!(held(&show).chain, cue.chain);

    done(&mut show, "cue fx set reverb none").unwrap();
    let names = |show: &Show| held(show).included().into_iter().map(|(name, _)| name).collect::<Vec<_>>();
    assert_eq!(names(&show), [EffectRef::first(Eq)]);
    let part = |part| Field::Effect(EffectRef::first(Reverb), part);
    for of in [EffectPart::Whole, EffectPart::Value(EffectValue::Wet)] {
        assert_eq!(now(part(of), numbered(&show, "fx"), &show), Some(Given::Word("none")));
    }
    // Set to what it was, it is included all the same.
    let plan = done(&mut show, "cue fx set reverb wet 40").unwrap();
    assert_eq!(plan.changes[0].from, Some(Given::Word("none")));
    assert_eq!(names(&show).len(), 2);
    done(&mut show, "cue fx set eq off").unwrap();
    assert!(held(&show).chain[1].off && names(&show).len() == 2);

    // What it lacks comes in, as its target has it or as a new one; or by the list.
    done(&mut show, "cue fx remove effects reverb").unwrap();
    done(&mut show, "cue fx set targets cue sound and reverb on and limiter ceiling -3").unwrap();
    assert_eq!(kinds(&held(&show).chain), [Eq, Reverb, Limiter]);
    assert_eq!(value(&show, 1, EffectValue::Decay), 5.0);
    done(&mut show, "cue fx add effects delay").unwrap();
    assert_eq!(kinds(&held(&show).chain), [Eq, Reverb, Limiter, Delay]);
    let wrong = |line: &str| with_chains().check(&show, line).unwrap_err();
    assert!(matches!(wrong("cue fx set reverb 3 on"), Problem::NoneHas { .. }));
    assert!(matches!(wrong("cue fx set reverb wet none"), Problem::Value { .. }));
    // With a cue that sounds among them the effects are what that goes through.
    let plan = done(&mut show, "cue sound + fx set reverb off").unwrap();
    assert_eq!(plan.changes[0].skipped, [numbered(&show, "fx").id]);
    assert!(effects_of(&show, "sound")[0].off);
    done(&mut show, "cue fx set targets bus-effects 'foyer'").unwrap();
    let foyer = Given::BusEffects { id: "o2".into(), name: "Foyer".into() };
    assert_eq!(now(Field::Targets, numbered(&show, "fx"), &show), Some(foyer));
    assert!(done(&mut show, "cue fade set targets bus-effects 'foyer'").is_err());
    assert!(matches!(
        with_scene().check(&show, "insert effects").unwrap().edit,
        Some(Edit::Ui(Ui::Add(NewCue::Control(ControlKind::Effect), _)))
    ));
}

#[test]
fn effects_are_suggested_as_far_as_they_are_there() {
    let mut show = all_types();
    done(&mut show, "cue sound set effects reverb + reverb + eq").unwrap();
    done(&mut show, "bus 'Main' set effects reverb").unwrap();
    let now = with_chains();
    let next = |line: &str| now.next(&show, line);
    let has = |line: &str, word: &str| next(line).iter().any(|next| next == word);
    assert!(has("cue sound set ", "reverb") && !has("cue sound set ", "limiter"));
    assert!(has("cue sound set ", "effects") && !has("cue wait set ", "effects"));
    assert_eq!(
        next("cue sound set reverb "),
        [
            "2",
            "decay",
            "size",
            "pre-delay",
            "damping",
            "low-cut",
            "high-cut",
            "dry",
            "wet",
            "on",
            "off",
            "toggle"
        ]
    );
    assert_eq!(next("cue sound set eq band "), ["1", "2", "3", "4"]);
    assert_eq!(next("cue sound live eq band 2 "), ["freq", "gain", "q"]);
    assert_eq!(next("cue sound live eq "), ["band", "dry", "wet", "on", "off", "toggle"]);
    assert!(has("cue sound set reverb wet 5 and ", "reverb"), "there is more to it");
    assert!(has("bus 'Main' set ", "reverb") && !has("bus 'Main' set ", "eq"));
    let chains = next("cue sound add effects ");
    for word in ["eq", "limiter", "telephone", "\"House/Cave\"", "\"Mine/Cave\"", "\"Radio play\""] {
        assert!(chains.iter().any(|next| next == word), "{word}: {chains:?}");
    }
    assert!(!has("cue sound remove effects ", "telephone"));
    assert!(
        has("cue sound add effects ", "\"Radio play\"")
            && !has("cue sound remove effects ", "\"Radio play\"")
    );
    let off = |line: &str| {
        let completion = Now::default().with(&show, |scene| complete(line, scene));
        completion.suggestions.into_iter().map(|own| (own.insert, own.off)).collect::<Vec<_>>()
    };
    let bus = off("bus 'Main' live reverb ");
    assert!(bus.contains(&("off".into(), None)) && bus.contains(&("wet".into(), None)));
}

#[test]
fn wrong_lines_about_effects_have_their_fixes() {
    for (line, fixed) in [
        ("cue sound set equalizer off", "cue sound set eq off"),
        ("cue sound set reverb wet + 5", "cue sound set reverb wet by 5"),
        ("cue sound set reverb wet - 5", "cue sound set reverb wet by -5"),
        ("cue sound add fx eq", "cue sound add effects eq"),
        ("bus Main live reverb off", "bus \"Main\" live reverb off"),
        ("bus Main add effects eq", "bus \"Main\" add effects eq"),
        ("cue sound add effects Radio play", "cue sound add effects \"Radio play\""),
    ] {
        let found = corrections(line);
        assert!(found.iter().any(|found| found == fixed), "{line}: {found:?}");
    }
}

#[test]
fn help_lists_what_an_effect_can_be_set_to() {
    let rows = help(Some("reverb"));
    let text = format!("{rows:?}");
    for part in ["decay", "pre-delay", "wet"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(format!("{:?}", help(Some("eq"))).contains("Band"));
}
