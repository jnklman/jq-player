use serde_json::json;

use super::*;
use crate::board::{BoardButton, BoardPage, Cell};
use crate::checks::{ValueIssue, check_values};
use crate::edit::Editor;
use crate::file::ShowFile;
use crate::input::LiveCue;
use crate::model::SILENCE_DB;
use crate::model::{
    AllKeyword, ControlKind, CueId, GroupCue, PlaylistCue, PreviousKeyword, SoundCue, TargetMode, Targets,
    VolumeAction, show_file_json,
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

fn holding(targets: Targets, chain: Chain) -> Cue {
    Cue::new(CueKind::Effect(EffectCue { chain, ..EffectCue::new(targets) }))
}

fn held(cue: &Cue) -> &EffectCue {
    let CueKind::Effect(effect) = &cue.kind else { panic!("an effect cue") };
    effect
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
            let levels = levels.map(|level| kind.has_levels().then_some(level));
            assert_eq!(own, levels, "{kind:?}, on a bus: {on_bus}");
        }
    }
}

#[test]
fn every_value_has_a_range_its_default_is_in() {
    for kind in EffectType::ALL {
        let mut own = EffectKind::new(kind, false);
        for (value, number) in own.values() {
            assert!(value.is_of(kind) && value.range_in(kind).contains(&number), "{kind:?} {value:?}");
            let (min, max) = value.range_in(kind).into_inner();
            assert!(value.range().contains(&min) && value.range().contains(&max));
            for (to, set) in [(max + 1.0, max), (min - 1.0, min), (f64::NAN, min)] {
                assert!(own.set_value(value, to));
                assert_eq!(own.value(value), Some(set), "{kind:?} {value:?}");
            }
            let others = EffectType::ALL.into_iter().filter(|other| !value.is_of(*other));
            if matches!(value, EffectValue::Dry | EffectValue::Wet) {
                assert_eq!(others.clone().collect::<Vec<_>>(), [EffectType::Limiter, EffectType::Stereo]);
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

/// Silence is no number JSON has: it is the lowest one of the range.
#[test]
fn a_gate_down_to_silence_reads_back() {
    let mut gate = EffectKind::new(EffectType::Gate, false);
    assert!(gate.set_value(EffectValue::Range, f64::NEG_INFINITY));
    let range = gate.value(EffectValue::Range).unwrap();
    assert!(range.is_finite() && EffectValue::Range.is_silent_at(range));
    assert!(!EffectValue::Range.is_silent_at(range + 1.0) && !EffectValue::Threshold.is_silent_at(-60.0));
    let file = serde_json::to_value(Effect::new(gate.clone())).unwrap();
    assert_eq!((&file["kind"], &file["range_db"]), (&json!("gate"), &json!(-80.0)));
    assert_eq!(serde_json::from_value::<Effect>(file).unwrap().kind, gate);
}

#[test]
fn a_stereo_reads_back() {
    let stereo = Stereo { source: StereoSource::Right, invert_left: true, width: 1.5, ..Stereo::default() };
    let file = serde_json::to_value(EffectKind::Stereo(stereo)).unwrap();
    assert_eq!(
        [&file["source"], &file["invert_left"], &file["swap"]],
        [&json!("right"), &json!(true), &json!(false)]
    );
    assert_eq!(serde_json::from_value::<EffectKind>(file).unwrap(), EffectKind::Stereo(stereo));
}

#[test]
fn between_its_thresholds_a_gate_stays_as_it_is() {
    let gate = Gate { threshold_db: -40.0, range_db: -20.0, ..Gate::default() };
    for (input, open, closed) in
        [(-30.0, 0.0, 0.0), (-40.0, 0.0, 0.0), (-42.0, 0.0, 20.0), (-44.5, 20.0, 20.0)]
    {
        assert_eq!(
            (gate.reduction_db(input, true), gate.reduction_db(input, false)),
            (open, closed),
            "{input}"
        );
        assert!((gate.output_db(input, false) - (input - closed)).abs() < 1e-9);
    }
    let silent = Gate { range_db: -80.0, ..gate };
    assert_eq!(
        (silent.reduction_db(-50.0, true), silent.output_db(-50.0, true)),
        (f64::INFINITY, SILENCE_DB)
    );
    let beside = Gate { dry: 0.5, ..silent };
    assert!((beside.output_db(-50.0, true) - (-56.02)).abs() < 0.01);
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
    let left_alone = json!([twice, twice, EffectId::new()]);
    let holds = json!({
        "id": CueId::new(), "type": "effect", "targets": "all", "effects": effects, "left_alone": left_alone
    });
    show["cues"] = json!([group, holds]);

    let dir = jq_testdir::folder("jq-show-effects");
    let path = dir.join("Show.jqshow");
    std::fs::write(&path, serde_json::to_vec(&show).unwrap()).unwrap();
    let read = ShowFile::load(&path).unwrap().show;
    std::fs::remove_dir_all(dir).unwrap();

    let chains = read.all().into_iter().filter_map(|cue| cue.kind.effects());
    let cue = held(&read.cues[1]);
    let chains: Vec<_> = chains.chain([&read.busses[0].effects[..], &cue.chain[..]]).collect();
    assert_eq!(chains.len(), 4, "in a group, on the soundboard, of the bus and of the effect cue");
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
    assert_eq!(cue.left_alone, [cue.chain[0].id], "each once, and only what there is");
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
    assert_eq!([false, true].map(|on_bus| levels("large_church", on_bus)), [[1.0, 0.48], [0.0, 1.0]]);
    assert_eq!([false, true].map(|on_bus| levels("next_room", on_bus)), [[1.0, 0.4]; 2], "not only its room");
}

/// What had one loudspeaker is mono before anything else is made of it.
#[test]
fn telephones_and_radios_are_mono_from_the_start() {
    for key in ["telephone", "old_telephone", "old_radio"] {
        let preset = EFFECT_PRESETS.iter().find(|preset| preset.key == key).unwrap();
        for on_bus in [false, true] {
            let first = preset.effects(on_bus)[0].kind.clone();
            assert_eq!(first, EffectKind::Stereo(Stereo { width: 0.0, ..Stereo::default() }), "{key}");
        }
    }
}

/// Files without a mode have a plain gate; an expander lowers by its ratio.
#[test]
fn a_gate_can_be_an_expander() {
    let of = |mode| Gate { mode, threshold_db: -40.0, range_db: -30.0, ..Gate::default() };
    let written = |mode| serde_json::to_value(EffectKind::Gate(of(mode))).unwrap();
    let mut without = written(GateMode::Gate);
    without.as_object_mut().unwrap().remove("mode");
    assert_eq!(serde_json::from_value::<EffectKind>(without).unwrap(), EffectKind::Gate(of(GateMode::Gate)));
    for mode in GateMode::ALL {
        assert_eq!(serde_json::from_value::<EffectKind>(written(mode)).unwrap(), EffectKind::Gate(of(mode)));
    }
    let lowered = |mode, input_db| -of(mode).reduction_db(input_db, false).abs();
    for (mode, near, further) in
        [(GateMode::Exp2, -5.0, -10.0), (GateMode::Exp3, -10.0, -20.0), (GateMode::Exp4, -15.0, -30.0)]
    {
        assert!((lowered(mode, -45.0) - near).abs() < 1e-9 && (lowered(mode, -50.0) - further).abs() < 1e-9);
        assert_eq!((lowered(mode, -40.0).abs(), lowered(mode, -90.0)), (0.0, -30.0), "within its range");
    }
    assert!((lowered(GateMode::Gate, -45.0) - -30.0).abs() < 1e-9);
}

/// What makes noise stands behind all that would filter or raise it.
#[test]
fn only_the_old_radio_is_noisy_and_that_at_its_end() {
    let noisy = |key: &str| -> Vec<bool> {
        let preset = EFFECT_PRESETS.iter().find(|preset| preset.key == key).unwrap();
        let makes = |value, effect: &Effect| effect.kind.value(value).is_some_and(|share| share > 0.0);
        let noisy = |effect| makes(EffectValue::Noise, effect) || makes(EffectValue::Crackle, effect);
        preset.effects(false).iter().map(noisy).collect()
    };
    assert_eq!(noisy("old_radio"), [false, false, false, false, true]);
    assert_eq!(noisy("telephone"), [false; 5]);
    assert_eq!(noisy("old_telephone"), [false; 5]);
    assert!(!EffectKind::Lofi(Lofi::default()).values().iter().any(|(value, share)| {
        matches!(value, EffectValue::Noise | EffectValue::Crackle) && *share > 0.0
    }));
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
fn an_effect_cue_starts_as_a_copy_of_its_first_target_with_effects() {
    use EffectType::*;
    let targets = [sound(Chain::default()), sound(chain(&[Reverb, Eq])), sound(chain(&[Delay]))];
    let mut cue = holding(Targets::Cues(targets.iter().map(|cue| cue.id).collect()), Chain::default());
    let mut show = Show { cues: targets.to_vec(), ..Show::default() };
    show.fill_effect_cue(&mut cue);
    let own = show.cues[1].kind.chain().unwrap();
    let state = &held(&cue).chain;
    assert!(state.iter().zip(own.iter()).all(|(one, other)| one.kind == other.kind && one.id != other.id));
    assert_eq!((state.len(), held(&cue).changes_nothing()), (2, false));
    // What is there is never replaced.
    let before = cue.clone();
    show.cues.remove(1);
    show.fill_effect_cue(&mut cue);
    assert_eq!(cue, before);
    // "Previous" goes by its place, a bus has a chain too.
    let previous = holding(Targets::Previous(PreviousKeyword::Previous), Chain::default());
    let on_bus = holding(Targets::BusEffects { bus_effects: "main".into() }, Chain::default());
    show.busses[0].effects = chain(&[Limiter]);
    show.cues.extend([previous, on_bus]);
    for (at, kind) in [(2, Delay), (3, Limiter)] {
        let mut cue = show.cues[at].clone();
        show.fill_effect_cue(&mut cue);
        assert_eq!(EffectRef::all(&held(&cue).chain), [EffectRef::first(kind)]);
    }
}

#[test]
fn what_is_left_alone_stays_so_when_the_state_is_taken_anew() {
    use EffectType::*;
    let mut cue = EffectCue::new(Targets::All(AllKeyword::All));
    cue.take_state(&chain(&[Eq, Reverb, Reverb]));
    let ids: Vec<_> = cue.chain.iter().map(|effect| effect.id).collect();
    cue.set_included(ids[1], false);
    cue.set_included(ids[2], false);
    cue.set_included(ids[2], true);
    let included = |cue: &EffectCue| cue.included().into_iter().map(|(name, _)| name).collect::<Vec<_>>();
    assert_eq!(included(&cue), [EQ, REVERB_2]);
    cue.take_state(&chain(&[Limiter, Reverb]));
    assert_eq!(included(&cue), [EffectRef::first(Limiter)]);
    assert_eq!(cue.left_alone, [ids[1]]);
    cue.take_state(&chain(&[Limiter]));
    assert!(cue.left_alone.is_empty() && !cue.changes_nothing());
}

#[test]
fn choices_are_taken_over_beside_the_numbers() {
    let mut own = Equalizer::default();
    own.bands[0].gain_db = 3.0;
    let mut other = Equalizer { bands: own.bands[..2].to_vec(), ..own.clone() };
    let (own, same) = (EffectKind::Eq(own), EffectKind::Eq(Equalizer::default()));
    assert!(own.has_choices_of(&same));
    (other.bands[0].shape, other.bands[0].gain_db, other.wet) = (BandShape::LowCut, -9.0, 0.5);
    let taken = own.with_choices_of(&EffectKind::Eq(other.clone()));
    let EffectKind::Eq(eq) = &taken else { panic!() };
    assert_eq!(
        (eq.bands.len(), eq.bands[0].shape, eq.bands[0].gain_db, eq.wet),
        (2, BandShape::LowCut, 3.0, 1.0)
    );
    assert!(taken.has_choices_of(&EffectKind::Eq(other)) && !taken.has_choices_of(&own));
    let back = taken.with_choices_of(&own);
    assert_eq!(back.value(EffectValue::BandFreq { band: 4 }), own.value(EffectValue::BandFreq { band: 4 }));
    let delay = |ping_pong| EffectKind::Delay(Delay { ping_pong, ..Delay::default() });
    assert!(!delay(true).has_choices_of(&delay(false)) && !own.has_choices_of(&delay(true)));
    let stereo = |swap, width| EffectKind::Stereo(Stereo { swap, width, ..Stereo::default() });
    assert!(stereo(true, 0.0).has_choices_of(&stereo(true, 2.0)));
    assert!(!stereo(true, 1.0).has_choices_of(&stereo(false, 1.0)));
    assert_eq!(stereo(false, 0.5).with_choices_of(&stereo(true, 2.0)), stereo(true, 0.5));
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
fn an_effect_cue_that_changes_nothing_or_adds_too_much_is_reported() {
    use EffectType::*;
    use ValueIssue::*;
    let own = |count| sound(chain(&vec![Limiter; count]));
    let (full, roomy) = (own(MAX_EFFECTS), own(MAX_EFFECTS - 1));
    let [on_full, on_roomy] = [&full, &roomy].map(|cue| Targets::Cues(vec![cue.id]));
    let both = Targets::Cues(vec![full.id, roomy.id]);
    let mut show = Show { cues: vec![full, roomy], ..Show::default() };
    show.busses[0].effects = chain(&[Eq; MAX_EFFECTS]);
    let check = |targets: &Targets, effects: &[Effect]| {
        check_values(&holding(targets.clone(), effects.to_vec().into()), &show)
    };
    let no_room = [NoRoomForEffects { max: MAX_EFFECTS }];
    let state = chain(&[Limiter, Reverb]);
    assert_eq!(check(&on_roomy, &state), []);
    assert_eq!(check(&on_full, &state), no_room);
    assert_eq!(check(&both, &state), no_room);
    assert_eq!(check(&Targets::BusEffects { bus_effects: "main".into() }, &state), no_room);
    // Off, or left alone, it adds nothing.
    let off = [state[0].clone(), Effect { off: true, ..state[1].clone() }];
    assert_eq!(check(&on_full, &off), []);
    let mut cue = holding(on_full, state.clone());
    let CueKind::Effect(effect) = &mut cue.kind else { panic!() };
    effect.set_included(state[1].id, false);
    assert_eq!(check_values(&cue, &show), []);
    let CueKind::Effect(effect) = &mut cue.kind else { panic!() };
    effect.set_included(state[0].id, false);
    assert_eq!(check_values(&cue, &show), [ChangesNoEffect]);
    // No target at all is reported as such, not here.
    assert_eq!(check(&Targets::Cues(vec![]), &[]), [ChangesNoEffect]);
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

fn keyed(bus: Option<&str>) -> Effect {
    let kind = Compressor { side_chain: bus.map(String::from), ..Compressor::default() };
    Effect::new(EffectKind::Compressor(kind))
}

/// The one of the compressor at `at`.
fn side_chain(chain: &[Effect], at: usize) -> Option<&str> {
    chain[at].kind.side_chain()
}

#[test]
fn a_side_chain_is_a_choice_and_in_the_file_only_if_there_is_one() {
    let json = |bus| serde_json::to_value(keyed(bus)).unwrap();
    assert_eq!((json(None).get("side_chain"), &json(Some("foyer"))["side_chain"]), (None, &json!("foyer")));
    let (own, foyer) = (keyed(None).kind, keyed(Some("foyer")).kind);
    assert_eq!(serde_json::from_value::<Effect>(json(Some("foyer"))).unwrap().kind, foyer);
    assert!(!own.has_choices_of(&foyer) && foyer.has_choices_of(&foyer));
    let mut moved = own.clone();
    moved.set_value(EffectValue::Threshold, -50.0);
    let both = moved.with_choices_of(&foyer);
    assert_eq!((both.side_chain(), both.value(EffectValue::Threshold)), (Some("foyer"), Some(-50.0)));
    assert_eq!((foyer.nameless().side_chain(), own.nameless().side_chain()), (Some(""), None));
    for kind in EffectType::ALL {
        let mut any = EffectKind::new(kind, false);
        any.set_side_chain(Some("foyer".into()));
        assert_eq!(any.side_chain().is_some(), kind.has_side_chain());
        if kind.has_side_chain() {
            let read = serde_json::to_value(Effect::new(any.clone())).unwrap();
            assert_eq!(serde_json::from_value::<Effect>(read).unwrap().kind, any);
            let own = EffectKind::new(kind, false);
            assert!(!own.has_choices_of(&any) && own.is_like(&any) && any.with_choices_of(&own) == own);
            assert_eq!(any.nameless().side_chain(), Some(EffectKind::NO_BUS));
        }
    }
}

/// The bus is chosen here: that is no change of the preset, and what brings a later version leaves it.
#[test]
fn a_chosen_side_chain_is_no_change_and_stays() {
    let preset = |bus, revision| ChainRef { effects: vec![keyed(bus)], ..preset(&[], revision) };
    let louder = |mut preset: ChainRef| {
        preset.effects[0].kind.set_value(EffectValue::Gain, 12.0);
        preset
    };
    let (own, nameless) = (None, Some(""));
    // What the preset has, what was chosen here, what its next version has, and what is there then.
    for (has, chosen, next, then) in [
        (nameless, Some("foyer"), nameless, Some("foyer")),
        (nameless, Some("foyer"), own, Some("foyer")),
        (own, Some("foyer"), own, Some("foyer")),
        (nameless, own, nameless, own),
        (own, own, nameless, nameless),
        (nameless, nameless, own, own),
    ] {
        let mut chain = Chain::from(preset(has, 1));
        chain[0].kind.set_side_chain(chosen.map(String::from));
        chain.mend();
        let chain: Chain = serde_json::from_value(serde_json::to_value(&chain).unwrap()).unwrap();
        assert!(!chain.is_changed(0), "{has:?}, {chosen:?}");
        let mut taken = chain.clone();
        assert!(taken.take(0, &louder(preset(next, 2))));
        assert_eq!(
            (side_chain(&taken, 0), taken.is_changed(0)),
            (then, false),
            "{has:?}, {chosen:?}, {next:?}"
        );
        assert_eq!(taken[0].kind.value(EffectValue::Gain), Some(12.0));
        // The same once more: what was chosen is still known as chosen.
        assert!(taken.take(0, &preset(next, 3)));
        assert_eq!(side_chain(&taken, 0), then);
        // As from there, once it was stored there.
        let mut edited = chain.clone();
        edited[0].kind.set_value(EffectValue::Gain, 12.0);
        assert!(edited.is_changed(0));
        edited.adopt(0, &louder(preset(nameless, 2)));
        assert_eq!((side_chain(&edited, 0), edited.is_changed(0)), (chosen, false));
        assert_eq!(side_chain(&edited.presets()[0].effects, 0), nameless);
    }
    assert!(!preset(own, 1).is_like(&preset(nameless, 2)), "that one is to be followed");
}

#[test]
fn a_chain_that_takes_the_place_of_another_goes_by_its_bus_if_it_names_none() {
    let old = [keyed(Some("foyer")), keyed(None)];
    let place = |new: Vec<Effect>| {
        let mut new = Chain::from(new);
        new.keep_ids(&old);
        new.iter().map(|effect| effect.kind.side_chain().map(String::from)).collect::<Vec<_>>()
    };
    let [none, foyer, nameless] = [None, Some("foyer".to_owned()), Some(String::new())];
    assert_eq!(place(vec![keyed(Some("")), keyed(Some(""))]), [foyer, nameless.clone()]);
    assert_eq!(
        place(vec![keyed(None), keyed(Some("")), keyed(Some(""))]),
        [none, nameless.clone(), nameless]
    );
}

#[test]
fn a_side_chain_without_its_bus_is_reported() {
    use ValueIssue::*;
    let unknown = |bus: &str| SideChainUnknown { bus: bus.into() };
    let mut show = Show::default();
    let of = |effects: &[Effect], show: &Show| check_values(&sound(effects.to_vec().into()), show);
    assert_eq!(of(&[keyed(None), keyed(Some("main"))], &show), []);
    assert_eq!(
        of(&[keyed(Some("gone")), keyed(Some("gone")), keyed(Some(""))], &show),
        [unknown("gone"), unknown("")]
    );
    assert_eq!(of(&[Effect { off: true, ..keyed(Some("gone")) }], &show), []);
    let mut cue =
        holding(Targets::BusEffects { bus_effects: "main".into() }, vec![keyed(Some("gone"))].into());
    assert_eq!(check_values(&cue, &show), [unknown("gone")]);
    let CueKind::Effect(effect) = &mut cue.kind else { panic!() };
    effect.set_included(effect.chain[0].id, false);
    assert_eq!(check_values(&cue, &show), [ChangesNoEffect]);
    show.busses.extend((1..=crate::MAX_BUSSES).map(|i| crate::Bus::new(format!("b{i}"), format!("Bus {i}"))));
    let last = format!("b{}", crate::MAX_BUSSES);
    let beyond = SideChainBeyondLimit { bus: format!("Bus {}", crate::MAX_BUSSES), max: crate::MAX_BUSSES };
    assert_eq!(of(&[keyed(Some(&last))], &show), [beyond]);
}
