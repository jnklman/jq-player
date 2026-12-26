use serde_json::json;

use super::*;
use crate::board::{BoardButton, BoardPage, Cell};
use crate::bus::Bus;
use crate::bus::BusSend;
use crate::checks::{ValueIssue, check_values};
use crate::edit::Editor;
use crate::file::ShowFile;
use crate::input::LiveCue;
use crate::model::SILENCE_DB;
use crate::model::{
    AllKeyword, ControlKind, CueId, GroupCue, PlaylistCue, SoundCue, TargetMode, Targets, VolumeAction,
    show_file_json,
};

fn effect(kind: EffectType) -> Effect {
    Effect::new(EffectKind::new(kind, false))
}

fn chain(kinds: &[EffectType]) -> Chain {
    kinds.iter().map(|&kind| effect(kind)).collect::<Vec<_>>().into()
}

fn sound(effects: Chain) -> Cue {
    Cue::new(CueKind::Sound(SoundCue { effects, ..SoundCue::new("a.wav") }))
}

fn fade(effect: EffectRef, values: &[(EffectValue, f64)]) -> EffectFade {
    let values = values.iter().map(|&(value, to)| ValueFade { value, to }).collect();
    EffectFade { values, ..EffectFade::new(effect) }
}

fn fading(targets: Targets, fades: Vec<EffectFade>) -> Cue {
    Cue::new(CueKind::Effect(EffectCue { fades, ..EffectCue::new(targets) }))
}

const REVERB: EffectRef = EffectRef { kind: EffectType::Reverb, number: 1 };
const REVERB_2: EffectRef = EffectRef { kind: EffectType::Reverb, number: 2 };
const EQ: EffectRef = EffectRef { kind: EffectType::Eq, number: 1 };

#[test]
fn an_effect_is_flat_in_the_file_and_reads_back() {
    for kind in EffectType::ALL {
        let own = Effect { off: true, ..effect(kind) };
        let json = serde_json::to_value(&own).unwrap();
        assert_eq!((&json["kind"], &json["off"]), (&json!(kind.name()), &json!(true)));
        assert_eq!(serde_json::to_value(kind).unwrap(), kind.name());
        assert_eq!(serde_json::from_value::<Effect>(json).unwrap(), own);
        // What is missing has its default, whole numbers are numbers.
        let short: Effect = serde_json::from_value(json!({ "kind": kind.name() })).unwrap();
        assert_eq!((short.id, short.off, short.kind), (EffectId::NONE, false, EffectKind::new(kind, false)));
    }
    let read: Effect = serde_json::from_value(json!({ "kind": "delay", "time": 1 })).unwrap();
    assert_eq!(read.kind.value(EffectValue::Time), Some(1.0));
    let nameless = serde_json::to_value(Effect { id: EffectId::NONE, ..effect(EffectType::Eq) }).unwrap();
    assert!(nameless.get("id").is_none());
}

#[test]
fn new_effects_change_little_and_a_room_or_echo_on_a_bus_is_all_that_is_heard() {
    let EffectKind::Eq(eq) = EffectKind::new(EffectType::Eq, false) else { panic!() };
    assert_eq!(eq.bands.len(), 4);
    assert!([20.0, 300.0, 9000.0].iter().all(|&freq| eq.response_db(freq, 48_000.0).abs() < 1e-9));
    for kind in EffectType::ALL {
        let on_cue =
            if matches!(kind, EffectType::Delay | EffectType::Reverb) { [1.0, 0.3] } else { [0.0, 1.0] };
        for (on_bus, levels) in [(false, on_cue), (true, [0.0, 1.0])] {
            let made = EffectKind::new(kind, on_bus);
            let own = [EffectValue::Dry, EffectValue::Wet].map(|value| made.value(value));
            let levels = levels.map(|level| (kind != EffectType::Limiter).then_some(level));
            assert_eq!(own, levels, "{kind:?}, on a bus: {on_bus}");
        }
    }
}

#[test]
fn every_value_has_a_range_its_default_is_in() {
    for kind in EffectType::ALL {
        let mut own = EffectKind::new(kind, false);
        for (value, number) in own.values() {
            assert!(value.is_of(kind) && value.range().contains(&number), "{kind:?} {value:?}");
            let (min, max) = value.range().into_inner();
            for (to, set) in [(max + 1.0, max), (min - 1.0, min), (f64::NAN, min)] {
                assert!(own.set_value(value, to));
                assert_eq!(own.value(value), Some(set), "{kind:?} {value:?}");
            }
            let others = EffectType::ALL.into_iter().filter(|other| !value.is_of(*other));
            if matches!(value, EffectValue::Dry | EffectValue::Wet) {
                assert_eq!(others.clone().collect::<Vec<_>>(), [EffectType::Limiter]);
            }
            for other in others {
                assert!(!EffectKind::new(other, false).set_value(value, number));
            }
        }
    }
    let mut eq = EffectKind::new(EffectType::Eq, false);
    assert!(!eq.set_value(EffectValue::BandFreq { band: 5 }, 100.0) && eq.value(EffectValue::Time).is_none());
    assert!(!EffectValue::BandQ { band: 9 }.is_of(EffectType::Eq));
}

#[test]
fn an_effect_cue_fades_no_levels_of_a_limiter() {
    let limiter = EffectRef::first(EffectType::Limiter);
    let mut cue = EffectCue::new(Targets::Cues(Vec::new()));
    cue.fades = vec![fade(
        limiter,
        &[(EffectValue::Wet, 0.5), (EffectValue::Ceiling, -6.0), (EffectValue::Dry, 1.0)],
    )];
    cue.mend();
    assert_eq!(cue.fades, [fade(limiter, &[(EffectValue::Ceiling, -6.0)])]);
}

#[test]
fn what_a_file_holds_is_brought_into_what_can_be_set() {
    let band = json!({ "shape": "bell", "freq": 5, "gain_db": -40, "q": 0, "slope": 26 });
    let twice = EffectId::new();
    let mut effects = vec![
        json!({ "id": twice, "kind": "eq", "bands": vec![band; 10] }),
        json!({ "id": twice, "kind": "delay", "time": 60, "feedback": 2 }),
        json!({ "kind": "limiter", "ceiling_db": 3, "dry": 1 }),
    ];
    effects.extend(vec![json!({ "kind": "reverb" }); 7]);
    let own = |id: CueId| json!({ "id": id, "type": "sound", "file": "a.wav", "effects": effects });
    let mut show = serde_json::to_value(Show::default()).unwrap();
    show["busses"][0]["effects"] = json!(effects);
    let mut page = serde_json::to_value(BoardPage::new("Page".into())).unwrap();
    let button = BoardButton::own(Cell::new(0, 0), sound(Chain::default()));
    page["buttons"] = json!([button]);
    page["buttons"][0]["cue"] = own(CueId::new());
    show["soundboard"] = json!([page]);
    let group = json!({ "id": CueId::new(), "type": "group", "cues": [own(CueId::new())] });
    let twice = |value: &str, to: f64| json!({ "value": value, "to": to });
    let values = [twice("wet", 7.0), twice("wet", 0.5), twice("time", 1.0), twice("decay", 1.0)];
    let fades = json!([
        { "kind": "reverb", "values": values }, { "kind": "reverb", "number": 1, "on": true },
        { "kind": "reverb", "number": 2 }
    ]);
    show["cues"] = json!([group, { "id": CueId::new(), "type": "effect", "targets": "all", "fades": fades }]);

    let dir = std::env::temp_dir().join(format!("jq-show-effects-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Show.jqshow");
    std::fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
    let read = ShowFile::load(&path).unwrap().show;
    std::fs::remove_dir_all(dir).unwrap();

    let chains = read.all().into_iter().filter_map(|cue| cue.kind.effects());
    let chains: Vec<_> = chains.chain([&read.busses[0].effects[..]]).collect();
    assert_eq!(chains.len(), 3, "in a group, on the soundboard and of the bus");
    for chain in chains {
        assert_eq!(chain.len(), MAX_EFFECTS);
        let ids: HashSet<_> = chain.iter().map(|effect| effect.id).collect();
        assert!(ids.len() == MAX_EFFECTS && !ids.contains(&EffectId::NONE));
        let EffectKind::Eq(eq) = &chain[0].kind else { panic!() };
        let lowest = EqBand {
            shape: BandShape::Bell,
            freq: 20.0,
            gain_db: -18.0,
            q: 0.1,
            slope: Slope::Db24,
            off: false,
        };
        assert_eq!(eq.bands, [lowest; MAX_BANDS]);
        let value = |i: usize, value| chain[i].kind.value(value).unwrap();
        assert_eq!((value(1, EffectValue::Time), value(1, EffectValue::Feedback)), (4.0, 0.95));
        assert_eq!(value(2, EffectValue::Ceiling), 0.0);
    }
    let CueKind::Effect(cue) = &read.cues[1].kind else { panic!() };
    let first = fade(REVERB, &[(EffectValue::Wet, 1.0), (EffectValue::Decay, 1.0)]);
    assert_eq!(cue.fades, [first, EffectFade::new(REVERB_2)], "the first entry of each counts");
}

#[test]
fn chains_are_left_out_while_empty() {
    let mut show = Show {
        cues: vec![
            sound(Chain::default()),
            Cue::new(CueKind::Live(LiveCue::new("mic"))),
            Cue::new(CueKind::Playlist(PlaylistCue::new(vec!["a.wav".into()]))),
        ],
        ..Show::default()
    };
    show.busses[0].name = "Hall".into();
    let file = |show: &Show| String::from_utf8(show_file_json(show)).unwrap();
    assert!(!file(&show).contains("effects"));
    let read: Show = serde_json::from_str(&file(&show)).unwrap();
    assert!(read.cues.iter().all(|cue| cue.kind.effects() == Some(&[])), "missing: none");
    for cue in &mut show.cues {
        *cue.kind.effects_mut().unwrap() = chain(&[EffectType::Eq]);
    }
    show.busses[0].effects = chain(&[EffectType::Limiter]);
    assert_eq!(serde_json::from_str::<Show>(&file(&show)).unwrap(), show);
    assert!(!file(&show).contains("\"off\""));
}

#[test]
fn cues_that_sound_have_effects_and_an_item_those_of_its_playlist() {
    let effects = chain(&[EffectType::Delay]);
    let list = PlaylistCue { effects: effects.clone(), ..PlaylistCue::new(vec!["a.wav".into()]) };
    assert_eq!(list.item(0).unwrap().effects, effects);
    assert!(CueKind::Playlist(list).can_have_effects());
    let mut group = CueKind::Group(GroupCue { cues: vec![sound(effects)], ..GroupCue::default() });
    assert!(!group.can_have_effects() && group.effects_mut().is_none());
    assert!(!CueKind::control(ControlKind::Effect, Targets::All(AllKeyword::All)).can_have_effects());
}

#[test]
fn copies_and_linked_cues_keep_their_chains() {
    let effects = chain(&[EffectType::Eq, EffectType::Reverb]);
    let mut editor = Editor::new(Show { cues: vec![sound(effects.clone())], ..Show::default() });
    let id = editor.show().cues[0].id;
    let copy = editor.duplicate(id, false).unwrap();
    let linked = editor.duplicate(id, true).unwrap();
    let of = |editor: &Editor, id| editor.show().cue(id).unwrap().kind.chain().unwrap().clone();
    assert!([copy, linked].iter().all(|&id| of(&editor, id) == effects));

    let mut cue = editor.show().cue(id).unwrap().clone();
    let own = cue.kind.effects_mut().unwrap();
    let again = own[1].clone();
    own.push(again);
    own[0].off = true;
    assert!(editor.update(cue));
    let edited = of(&editor, id);
    assert_eq!(edited.len(), 3);
    assert!(edited[0].off && edited[1] == effects[1] && edited[2].id != edited[1].id);
    assert_eq!(edited[2].kind, edited[1].kind);
    assert_eq!((of(&editor, linked), of(&editor, copy)), (edited.clone(), effects.clone()));
    editor.undo();
    assert_eq!((of(&editor, id), of(&editor, linked)), (effects.clone(), effects));
    editor.redo();
    assert_eq!(of(&editor, id), edited);
}

#[test]
fn an_effect_is_named_by_its_kind_and_place() {
    use EffectType::*;
    let effects = chain(&[Reverb, Eq, Reverb]);
    assert_eq!(EffectRef::all(&effects), [REVERB, EQ, REVERB_2]);
    assert_eq!(EffectRef::of(&effects, effects[2].id), Some(REVERB_2));
    assert_eq!(EffectRef::of(&effects, EffectId::new()), None);
    assert_eq!(REVERB_2.find(&effects), Some(&effects[2]));
    assert_eq!(REVERB_2.find(&effects[..2]), None);
    assert_eq!(serde_json::from_value::<EffectRef>(json!({ "kind": "eq" })).unwrap(), EQ);

    // A chain in the place of another goes on with its effects.
    let mut new = chain(&[Eq, Reverb, Delay]);
    new[2].id = effects[1].id;
    keep_effect_ids(&mut new, &effects);
    assert_eq!([new[0].id, new[1].id], [effects[1].id, effects[0].id]);
    assert!(!effects.iter().any(|old| old.id == new[2].id));
}

#[test]
fn presets_are_chains_as_they_can_be_set() {
    for preset in EFFECT_PRESETS {
        for on_bus in [false, true] {
            let made = preset.effects(on_bus);
            let mut mended = made.clone();
            mend_effects(&mut mended);
            assert_eq!(made, mended, "{}", preset.key);
        }
    }
    let levels = |key: &str, on_bus| {
        let preset = EFFECT_PRESETS.iter().find(|preset| preset.key == key).unwrap();
        let kind = preset.effects(on_bus).last().unwrap().kind.clone();
        [EffectValue::Dry, EffectValue::Wet].map(|value| kind.value(value).unwrap())
    };
    assert_eq!([false, true].map(|on_bus| levels("large_church", on_bus)), [[1.0, 0.8], [0.0, 1.0]]);
    assert_eq!([false, true].map(|on_bus| levels("next_room", on_bus)), [[1.0, 0.4]; 2], "not only its room");
}

#[test]
fn the_response_is_that_of_the_shapes() {
    let rate = 48_000.0;
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let at = |shape, gain_db, freq| {
        EqBand { shape, freq: 500.0, gain_db, q, ..EqBand::default() }.response_db(freq, rate)
    };
    for (shape, gain_db, freq, db) in [
        (BandShape::Bell, 12.0, 500.0, 12.0),
        (BandShape::Bell, -12.0, 500.0, -12.0),
        (BandShape::Bell, 12.0, 20_000.0, 0.0),
        (BandShape::Notch, 9.0, 500.0, SILENCE_DB),
        (BandShape::Notch, 9.0, 20.0, 0.0),
        (BandShape::LowShelf, 6.0, 20.0, 6.0),
        (BandShape::LowShelf, 6.0, 500.0, 3.0),
        (BandShape::HighShelf, -6.0, 15_000.0, -6.0),
        (BandShape::HighShelf, -6.0, 500.0, -3.0),
        (BandShape::LowCut, 9.0, 500.0, -3.01),
        (BandShape::HighCut, 9.0, 20.0, 0.0),
        (BandShape::HighCut, 9.0, 500.0, -3.01),
    ] {
        assert!((at(shape, gain_db, freq) - db).abs() < 0.05, "{shape:?} {gain_db} at {freq}");
    }
    assert!(at(BandShape::HighCut, 0.0, 30_000.0).is_finite());
    for slope in Slope::ALL {
        for (shape, freqs) in [(BandShape::LowCut, [100.0, 50.0]), (BandShape::HighCut, [2000.0, 4000.0])] {
            let cut = EqBand { shape, freq: 500.0, slope, q, ..EqBand::default() };
            assert!((cut.response_db(500.0, rate) + 3.01).abs() < 0.01, "{slope:?}");
            let [near, far] = freqs.map(|freq| cut.response_db(freq, 1e6));
            assert!(far == SILENCE_DB || (near - far - f64::from(slope.db())).abs() < 0.5, "{slope:?}");
        }
    }
    let band = EqBand { shape: BandShape::Bell, freq: 500.0, gain_db: 6.0, q, ..EqBand::default() };
    let mut eq = Equalizer { bands: vec![band, band, EqBand { off: true, ..band }], ..Equalizer::default() };
    assert!((eq.response_db(500.0, rate) - 12.0).abs() < 1e-9);
    // With the signal itself beside it, which a cut turns by a quarter at its corner.
    (eq.dry, eq.wet) = (1.0, 0.5);
    assert!((eq.response_db(500.0, rate) - 9.51).abs() < 0.01);
    eq.bands = vec![EqBand { shape: BandShape::HighCut, ..band }];
    (eq.dry, eq.wet) = (1.0, 1.0);
    assert!((eq.response_db(500.0, rate) - 10.0 * 1.5f64.log10()).abs() < 0.01);
    assert!((eq.response_db(20.0, rate) - 6.02).abs() < 0.01);
}

#[test]
fn an_effect_cue_changes_only_what_it_lists() {
    use EffectType::*;
    let effects = chain(&[Reverb, Eq, Reverb]);
    let mut second = fade(REVERB_2, &[(EffectValue::Wet, 0.9)]);
    second.on = Some(false);
    let cue = EffectCue {
        fades: vec![second, fade(EQ, &[(EffectValue::BandGain { band: 2 }, 30.0)])],
        ..EffectCue::new(Targets::All(AllKeyword::All))
    };
    let after = cue.applied(&effects);
    assert_eq!(after[0], effects[0]);
    assert_eq!((after[2].off, after[2].kind.value(EffectValue::Wet)), (true, Some(0.9)));
    assert_eq!(after[2].kind.value(EffectValue::Decay), effects[2].kind.value(EffectValue::Decay));
    let changed: Vec<_> =
        after[1].kind.values().into_iter().filter(|v| !effects[1].kind.values().contains(v)).collect();
    assert_eq!(changed, [(EffectValue::BandGain { band: 2 }, 18.0)]);
    assert_eq!(cue.applied(&effects[..1]), effects[..1], "a target without them stays as it is");
    assert!(!cue.changes_nothing() && cue.fade_of(EQ).is_some() && cue.fade_of(REVERB).is_none());
}

#[test]
fn an_effect_cue_acts_on_cues_or_on_a_bus_itself() {
    let foyer = || "foyer".to_owned();
    let mut kind = CueKind::control(ControlKind::Effect, Targets::All(AllKeyword::All));
    let modes =
        [TargetMode::Previous, TargetMode::Cues, TargetMode::All, TargetMode::Bus, TargetMode::BusEffects];
    assert_eq!(kind.target_modes(false), modes);
    kind.pick_targets_by(TargetMode::BusEffects, Some("foyer"));
    let CueKind::Effect(cue) = &kind else { panic!() };
    assert_eq!(cue.fades_bus(), Some("foyer"));

    // Another type takes of the bus what it can change.
    let targets = |kind: &CueKind| kind.targets().cloned();
    let on_it = Some(Targets::Bus { bus: foyer() });
    assert_eq!(targets(&kind.convert(ControlKind::Pan).unwrap()), on_it);
    assert_eq!(targets(&kind.convert(ControlKind::Volume).unwrap()), on_it, "it fades out");
    let mut volume = CueKind::control(ControlKind::Volume, Targets::BusFader { bus_fader: foyer() });
    let CueKind::Volume(fader) = &mut volume else { panic!() };
    (fader.action, fader.duration) = (VolumeAction::FadeTo, Some(4.0));
    let CueKind::Effect(cue) = volume.convert(ControlKind::Effect).unwrap() else { panic!() };
    assert_eq!((cue.fades_bus(), cue.duration), (Some("foyer"), 4.0));
    let mut pan = CueKind::control(ControlKind::Pan, Targets::BusEffects { bus_effects: foyer() });
    pan.settle_bus_fader();
    assert_eq!(targets(&pan), on_it, "as a file edited by hand may have it");
    assert!(ControlKind::Effect.can_act_on(&sound(Chain::default())));
}

#[test]
fn what_an_effect_cue_cannot_change_is_reported() {
    use EffectType::*;
    use ValueIssue::*;
    let with = sound(chain(&[Eq, Reverb]));
    let without = sound(Chain::default());
    let mut foyer = sound(chain(&[Reverb]));
    *foyer.kind.busses_mut().unwrap() = vec![BusSend::new("foyer")];
    let group = Cue::new(CueKind::Group(GroupCue { cues: vec![foyer.clone()], ..GroupCue::default() }));
    let [has, none, inner] = [&with, &without, &group].map(|cue| Targets::Cues(vec![cue.id]));
    let both = Targets::Cues(vec![without.id, with.id]);
    let mut show = Show { cues: vec![with, without, group], ..Show::default() };
    show.busses.push(Bus { effects: chain(&[Limiter]), ..Bus::new("foyer", "Foyer") });
    let check =
        |targets: &Targets, fades: Vec<EffectFade>| check_values(&fading(targets.clone(), fades), &show);

    let wet = |effect| fade(effect, &[(EffectValue::Wet, 0.5)]);
    let missing = |effect| EffectMissing { effect };
    let on_foyer = Targets::Bus { bus: "foyer".into() };
    for targets in [&has, &both, &inner, &on_foyer, &Targets::All(AllKeyword::All)] {
        assert_eq!(check(targets, vec![wet(REVERB)]), [], "{targets:?}");
    }
    assert_eq!(check(&none, vec![wet(REVERB)]), [missing(REVERB)]);
    assert_eq!(check(&both, vec![wet(REVERB), wet(REVERB_2)]), [missing(REVERB_2)]);
    let band = |band| (EffectValue::BandQ { band }, 1.0);
    assert_eq!(check(&on_foyer, vec![fade(EQ, &[band(1)])]), [missing(EQ)]);
    assert_eq!(check(&has, vec![fade(EQ, &[band(4), band(6)])]), [EffectBandMissing { effect: EQ, band: 6 }]);
    let bus = |id: &str| Targets::BusEffects { bus_effects: id.into() };
    assert_eq!(check(&bus("foyer"), vec![wet(REVERB)]), [missing(REVERB)]);
    let limiter = EffectFade { on: Some(true), ..EffectFade::new(EffectRef::first(Limiter)) };
    assert_eq!(check(&bus("foyer"), vec![limiter]), []);

    assert_eq!(check(&has, vec![]), [ChangesNoEffect]);
    assert_eq!(check(&has, vec![EffectFade::new(REVERB)]), [ChangesNoEffect]);
    // No target at all is reported as such, not here.
    for targets in [Targets::Cues(vec![]), Targets::Cues(vec![CueId::new()]), bus("gone")] {
        assert_eq!(check(&targets, vec![wet(REVERB)]), []);
    }
}

/// A preset of `kinds` at `revision`, as a chain takes it.
fn preset(kinds: &[EffectType], revision: u32) -> ChainRef {
    ChainRef {
        library: Uuid::from_u128(7),
        preset: "cave".into(),
        revision,
        name: "Cave".into(),
        declined: None,
        effects: chain(kinds).to_vec(),
    }
}

/// The preset with its first effect at another wet level.
fn wetter(mut preset: ChainRef, wet: f64) -> ChainRef {
    preset.effects[0].kind.set_value(EffectValue::Wet, wet);
    preset
}

#[test]
fn a_chain_knows_what_of_a_preset_was_changed() {
    use EffectType::*;
    let mut own = chain(&[Eq]);
    own.append(preset(&[Reverb, Limiter], 1).into());
    own.append(chain(&[Delay]));
    let differs = |change: &dyn Fn(&mut Chain)| {
        let mut changed = own.clone();
        change(&mut changed);
        changed.mend();
        (changed.presets().len(), changed.is_changed(0))
    };
    assert_eq!(differs(&|_| ()), (1, false), "with effects before and after it");
    assert_eq!(differs(&|chain| _ = chain[1].kind.set_value(EffectValue::Wet, 0.9)), (1, true));
    assert_eq!(differs(&|chain| chain[2].off = true), (1, true), "a switch");
    assert_eq!(differs(&|chain| chain.swap(1, 2)), (1, true), "the order");
    assert_eq!(differs(&|chain| _ = chain.remove(1)), (1, true), "one removed");
    assert_eq!(differs(&|chain| chain.insert(2, effect(Eq))), (1, true), "one put between them");
    assert_eq!(differs(&|chain| chain.swap(0, 3)), (1, false), "the others");
    assert_eq!(differs(&|chain| drop(chain.drain(1..3))), (0, false), "nothing of it is left");
    let there_and_back = |chain: &mut Chain| {
        let wet = chain[1].kind.value(EffectValue::Wet).unwrap();
        chain[1].kind.set_value(EffectValue::Wet, 0.9);
        chain[1].kind.set_value(EffectValue::Wet, wet);
    };
    assert_eq!(differs(&there_and_back), (1, false));
}

#[test]
fn a_new_version_takes_the_place_of_the_old_effects() {
    use EffectType::*;
    let mut own = chain(&[Eq]);
    own.append(preset(&[Reverb, Limiter], 1).into());
    own.append(chain(&[Delay]));
    let ids: Vec<_> = own.iter().map(|effect| effect.id).collect();
    let new = wetter(preset(&[Reverb, Compressor, Limiter], 2), 0.7);
    assert!(own.take(0, &new));
    let kinds: Vec<_> = own.iter().map(|effect| effect.kind.of()).collect();
    assert_eq!(kinds, [Eq, Reverb, Compressor, Limiter, Delay]);
    assert_eq!([own[0].id, own[1].id, own[3].id, own[4].id], ids[..], "what sounds goes on");
    assert_eq!((own.presets()[0].revision, own.is_changed(0)), (2, false));

    // What was put between them stays, and what was removed comes back.
    own.remove(2);
    own.insert(2, effect(Eq));
    let between = own[2].id;
    assert!(own.is_changed(0) && own.take(0, &new) && !own.is_changed(0));
    assert_eq!((own.len(), own[4].id), (6, between));

    // Only as far as there is room.
    let more = preset(&[Eq; 6], 3);
    assert!(!own.has_room_for(0, &more) && !own.clone().take(0, &more));
}

#[test]
fn effects_that_are_as_in_a_preset_are_from_there() {
    use EffectType::*;
    let mut own = Chain::from(preset(&[Reverb], 1));
    own[0].kind.set_value(EffectValue::Wet, 0.7);
    own.adopt(0, &preset(&[Reverb], 2));
    assert!(own.is_changed(0) && own.presets()[0].revision == 1, "it is not that");
    own.adopt(0, &wetter(preset(&[Reverb], 2), 0.7));
    assert_eq!((own.is_changed(0), own.presets()[0].revision), (false, 2));

    let mut plain = chain(&[Reverb]);
    assert!(!plain.attach(&preset(&[Eq], 1)) && plain.attach(&preset(&[Reverb], 1)));
    assert_eq!((plain.presets().len(), plain.is_changed(0)), (1, false));
    plain.detach(0);
    assert!(plain.presets().is_empty() && plain.len() == 1);
}

#[test]
fn copies_of_a_chain_and_those_in_another_place_follow_too() {
    use EffectType::*;
    let mut own = Chain::from(preset(&[Reverb, Limiter], 1));
    own.append(Chain::from(ChainRef { preset: "other".into(), ..preset(&[Eq], 1) }));
    own[1].off = true;
    let copy = own.copy();
    assert!(copy.iter().all(|copied| own.iter().all(|effect| effect.id != copied.id)));
    assert_eq!([copy.is_changed(0), copy.is_changed(1)], [true, false]);
    let mut twice = own.clone();
    twice.append(copy);
    twice.mend();
    assert_eq!(twice.presets().len(), 4, "each its own");

    let old = chain(&[Limiter, Reverb]);
    let mut new = Chain::from(preset(&[Reverb, Limiter], 1));
    new.keep_ids(&old);
    assert_eq!([new[0].id, new[1].id], [old[1].id, old[0].id]);
    assert!(!new.is_changed(0));
}

#[test]
fn a_file_has_of_a_preset_only_what_the_chain_has_not() {
    use EffectType::*;
    let mut empty = Show { cues: vec![sound(Chain::default())], ..Show::default() };
    empty.busses[0].name = "Main".into();
    let show_with = |chain: &Chain| {
        let mut show = empty.clone();
        *show.cues[0].kind.effects_mut().unwrap() = chain.clone();
        show.busses[0].effects = chain.clone();
        show
    };
    let file = |chain: &Chain| String::from_utf8(show_file_json(&show_with(chain))).unwrap();
    let mut own = Chain::from(preset(&[Reverb, Limiter], 3));
    assert!(!file(&own).contains("original") && !file(&own).contains("declined"));
    let read = |chain: &Chain| serde_json::from_str::<Show>(&file(chain)).unwrap();
    assert_eq!(read(&own), show_with(&own));
    own[0].kind.set_value(EffectValue::Wet, 0.7);
    own.decline(0, 4);
    assert_eq!(read(&own), show_with(&own));
    own.remove(0);
    let back = read(&own);
    assert_eq!(back, show_with(&own));
    let chain = back.cues[0].kind.chain().unwrap();
    assert!(chain.is_changed(0) && chain.presets()[0].effects.len() == 2);
    assert_eq!(back.preset_chains().len(), 2);

    // Notes a file edited by hand can have: of effects that are not there, or twice for the same.
    let id = EffectId::new();
    let from = |ids: &[EffectId]| json!({ "library": Uuid::from_u128(7), "preset": "cave", "revision": 1, "ids": ids });
    let mut chain: Chain = serde_json::from_value(json!({
        "effects": [{ "id": id, "kind": "reverb" }],
        "effect_presets": [from(&[EffectId::new()]), from(&[id, id]), from(&[id]), from(&[])]
    }))
    .unwrap();
    chain.mend();
    assert_eq!((chain.presets().len(), chain.is_changed(0)), (1, false));
}

#[test]
fn linked_cues_follow_together() {
    let own = Chain::from(preset(&[EffectType::Reverb], 1));
    let mut editor = Editor::new(Show { cues: vec![sound(own)], ..Show::default() });
    let id = editor.show().cues[0].id;
    let linked = editor.duplicate(id, true).unwrap();
    let new = preset(&[EffectType::Reverb, EffectType::Limiter], 2);
    editor.change(|show| {
        for owner in show.preset_chains().into_iter().map(|(owner, _)| owner).collect::<Vec<_>>() {
            assert!(show.chain_mut(&owner).unwrap().take(0, &new));
        }
    });
    let of = |id| editor.show().cue(id).unwrap().kind.chain().unwrap();
    assert_eq!((of(id), of(id).len(), of(id).is_changed(0)), (of(linked), 2, false));
}
