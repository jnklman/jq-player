//! Effects that follow their library preset (`follow.rs`).

use jq_show::{
    Chain, ChainOwner, ChainRef, Compressor, Effect, EffectCue, EffectKind, EffectType, EffectValue, Targets,
};
use uuid::Uuid;

use super::*;

/// A show with cues and a bus, and a library of the operator's own with the chain "Cave", a reverb.
struct Rig {
    dir: PathBuf,
    writer: Writer,
    session: Session,
    library: Uuid,
    cave: ChainRef,
}

fn reverb(wet: f64) -> Effect {
    let mut kind = EffectKind::new(EffectType::Reverb, false);
    kind.set_value(EffectValue::Wet, wet);
    Effect::new(kind)
}

fn limiter() -> Effect {
    Effect::new(EffectKind::new(EffectType::Limiter, false))
}

impl Rig {
    fn new(name: &str) -> Self {
        let dir = tempdir(name);
        let (writer, _) = Writer::spawn();
        let libraries = Libraries::load(Some(dir.join("libraries")), Some(writer.clone()), None);
        let name = jq_library::Text(BTreeMap::from([("en".into(), "Mine".into())]));
        let library = libraries.create(name, String::new()).unwrap();
        let cave = libraries.save_chain(library, "Cave", &[reverb(0.3)]).unwrap();
        let session = open_session_with(&dir, &writer, libraries, &mut Vec::new());
        Self { dir, writer, session, library, cave }
    }

    /// Saves the show and opens it again, in edit mode, with these libraries.
    fn reopened(mut self, libraries: Libraries) -> Self {
        save(&mut self.session, &self.writer).unwrap();
        self.session = open_session_with(&self.dir, &self.writer, libraries, &mut Vec::new());
        self
    }

    fn libraries(&self) -> Libraries {
        self.writer.flush_all();
        Libraries::load(Some(self.dir.join("libraries")), Some(self.writer.clone()), None)
    }

    /// A cue with `effects`.
    fn cue(&mut self, effects: Chain) -> CueId {
        edit(&mut self.session, EditOp::AddLive { index: None, group: None }).unwrap();
        let mut cue = self.session.show().cues.last().unwrap().clone();
        *cue.kind.effects_mut().unwrap() = effects;
        let id = cue.id;
        edit(&mut self.session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
        id
    }

    /// A cue that follows "Cave".
    fn follower(&mut self) -> CueId {
        self.cue(Chain::from(self.cave.clone()).copy())
    }

    fn store(&self, effects: &[Effect]) {
        self.session.libraries.save_chain(self.library, "Cave", effects).unwrap();
    }

    fn chain(&self, id: CueId) -> &Chain {
        let chain = self.session.show().cue(id).unwrap().kind.chain().unwrap();
        assert_eq!(
            self.session.runner.show().cue(id).unwrap().kind.chain(),
            Some(chain),
            "the runner has it"
        );
        chain
    }

    fn wet(&self, id: CueId) -> f64 {
        self.chain(id)[0].kind.value(EffectValue::Wet).unwrap()
    }

    fn set_wet(&mut self, id: CueId, wet: f64) {
        let mut cue = self.session.show().cue(id).unwrap().clone();
        cue.kind.effects_mut().unwrap()[0].kind.set_value(EffectValue::Wet, wet);
        edit(&mut self.session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    }

    /// What the show thread does each time: the notices of what followed; the next time there is nothing more to do.
    fn follow(&mut self) -> Vec<Notice> {
        let mut notices = Vec::new();
        self.session.follow_presets(&mut notices);
        assert!(!self.session.follow_presets(&mut Vec::new()), "once is enough");
        notices
    }

    fn undo(&mut self) {
        edit(&mut self.session, EditOp::Undo).unwrap();
    }

    fn end(self) {
        drop(self.session);
        self.writer.flush_all();
        std::fs::remove_dir_all(self.dir).unwrap();
    }
}

fn updated(cues: usize, busses: usize) -> Notice {
    Notice::EffectsUpdated { presets: vec!["Cave".into()], cues, busses }
}

#[test]
fn cues_and_busses_follow_in_one_step_that_can_be_undone() {
    let mut rig = Rig::new("follow");
    let first = rig.follower();
    let mut more = Chain::from(vec![limiter()]);
    more.append(Chain::from(rig.cave.clone()).copy());
    let second = rig.cue(more);
    let on_bus = Chain::from(rig.cave.clone()).copy();
    edit(&mut rig.session, EditOp::SetBusEffects { bus: Bus::MAIN.into(), effects: on_bus }).unwrap();
    assert_eq!(rig.follow(), [], "as in the library");
    let before = rig.session.show().clone();
    let sounding = rig.chain(first)[0].id;

    rig.store(&[reverb(0.7), limiter()]);
    assert_eq!(rig.follow(), [updated(2, 1)]);
    assert_eq!((rig.wet(first), rig.chain(first).len(), rig.chain(first)[0].id), (0.7, 2, sounding));
    let kinds: Vec<_> = rig.chain(second).iter().map(|effect| effect.kind.of()).collect();
    assert_eq!(kinds, [EffectType::Limiter, EffectType::Reverb, EffectType::Limiter], "its own stays");
    assert_eq!(rig.session.show().busses[0].effects.len(), 2);

    // One undo takes back all of it, and it stays so.
    rig.undo();
    assert_eq!(rig.follow(), []);
    assert_eq!((rig.wet(first), rig.chain(second).len()), (0.3, 2));
    assert_eq!(rig.session.show().cues.len(), before.cues.len());
    assert!(rig.session.editor.can_redo());
    edit(&mut rig.session, EditOp::Redo).unwrap();
    assert_eq!((rig.follow(), rig.wet(first)), (vec![], 0.7));
    // Undoing more finds no version that would follow either.
    (0..4).for_each(|_| rig.undo());
    assert_eq!((rig.follow(), rig.wet(first)), (vec![], 0.3));

    // Nor after the show was closed, but a later revision is followed.
    let libraries = rig.libraries();
    let mut rig = rig.reopened(libraries);
    assert_eq!((rig.follow(), rig.wet(first)), (vec![], 0.3));
    assert!(!rig.session.editor.is_dirty());
    rig.store(&[reverb(0.8)]);
    assert_eq!((rig.follow(), rig.wet(first)), (vec![updated(1, 0)], 0.8));
    rig.end();
}

/// That a preset goes by a bus is followed, though not by which one; the one chosen here stays with later revisions and
/// is no change by hand.
#[test]
fn a_side_chain_is_followed_and_its_bus_kept() {
    let mut rig = Rig::new("follow-side-chain");
    let compressor = |ratio: f64, bus: Option<&str>| {
        let side_chain = bus.map(String::from);
        Effect::new(EffectKind::Compressor(Compressor { ratio, side_chain, ..Compressor::default() }))
    };
    let goes_by = |rig: &Rig, id| rig.chain(id)[0].kind.side_chain().map(String::from);
    rig.store(&[compressor(4.0, None)]);
    let first = rig.follower();
    rig.follow();
    assert_eq!((rig.chain(first).len(), goes_by(&rig, first)), (1, None));

    rig.store(&[compressor(4.0, Some("main"))]);
    assert_eq!(rig.follow(), [updated(1, 0)]);
    assert_eq!(goes_by(&rig, first).as_deref(), Some(EffectKind::NO_BUS));
    rig.undo();
    assert_eq!((rig.follow(), goes_by(&rig, first)), (vec![], None), "declined");
    edit(&mut rig.session, EditOp::Redo).unwrap();

    let mut cue = rig.session.show().cue(first).unwrap().clone();
    cue.kind.effects_mut().unwrap()[0].kind.set_side_chain(Some("main".into()));
    edit(&mut rig.session, EditOp::UpdateCue { cue: Box::new(cue) }).unwrap();
    assert!(rig.follow().is_empty() && !rig.chain(first).is_changed(0));
    rig.store(&[compressor(8.0, Some("other"))]);
    assert_eq!(rig.follow(), [updated(1, 0)]);
    let ratio = rig.chain(first)[0].kind.value(EffectValue::Ratio);
    assert_eq!((ratio, goes_by(&rig, first).as_deref()), (Some(8.0), Some("main")));
    rig.end();
}

/// An effect cue whose state is from a preset follows it too, and leaves alone what it did.
#[test]
fn the_state_of_an_effect_cue_follows() {
    let mut rig = Rig::new("follow-state");
    let mut held = EffectCue::new(Targets::BusEffects { bus_effects: Bus::MAIN.into() });
    held.chain = Chain::from(vec![limiter()]);
    held.chain.append(Chain::from(rig.cave.clone()).copy());
    held.set_included(held.chain[0].id, false);
    let state = Cue::new(CueKind::Effect(held.clone()));
    let id = state.id;
    rig.session.editor.change(|show| show.cues.push(state));
    assert_eq!(rig.follow(), []);
    rig.store(&[reverb(0.7), limiter()]);
    assert_eq!(rig.follow(), [updated(1, 0)]);
    let CueKind::Effect(now) = &rig.session.show().cue(id).unwrap().kind else { panic!() };
    assert_eq!((now.chain.len(), now.chain[1].kind.value(EffectValue::Wet)), (3, Some(0.7)));
    assert_eq!((now.chain[1].id, &now.left_alone), (held.chain[1].id, &held.left_alone));
    rig.end();
}

#[test]
fn what_was_changed_by_hand_stays_until_that_is_undone() {
    let mut rig = Rig::new("follow-changed");
    let cue = rig.follower();
    rig.set_wet(cue, 0.5);
    rig.store(&[reverb(0.7)]);
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.5));
    // Set back by hand it follows again.
    rig.set_wet(cue, 0.3);
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.7));
    rig.set_wet(cue, 0.4);
    rig.store(&[reverb(0.9)]);
    assert_eq!(rig.follow(), []);
    rig.undo();
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.9));
    rig.end();
}

#[test]
fn nothing_follows_in_show_mode_or_before_a_recovery_is_decided() {
    let mut rig = Rig::new("follow-show-mode");
    let cue = rig.follower();
    rig.follow();
    rig.session.set_show_mode(true, &mut Vec::new()).unwrap();
    rig.store(&[reverb(0.7)]);
    let revision = rig.session.editor.revision();
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.3));
    assert_eq!(rig.session.editor.revision(), revision);
    rig.session.set_show_mode(false, &mut Vec::new()).unwrap();
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.7));

    let other = rig.session.show().clone();
    rig.undo();
    rig.store(&[reverb(0.8)]);
    rig.session.recovery = Some((other, SystemTime::now()));
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.3));
    rig.session.recover(true, &mut Vec::new());
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.8));
    rig.end();
}

#[test]
fn a_show_is_brought_up_to_date_when_it_is_opened_but_never_back() {
    let mut rig = Rig::new("follow-open");
    let cue = rig.follower();
    let old = rig.libraries();
    rig.store(&[reverb(0.7)]);
    // Saved before it followed; the program with the library of now opens it.
    let libraries = rig.libraries();
    let mut rig = rig.reopened(libraries);
    assert!(!rig.session.editor.is_dirty());
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.7));
    assert!(rig.session.editor.is_dirty());

    // What is reverted by hand stays as saved, until the show is opened again.
    edit(&mut rig.session, EditOp::RevertToSaved).unwrap();
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.3));
    rig.set_wet(cue, 0.3);
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.3));
    let libraries = rig.libraries();
    let mut rig = rig.reopened(libraries);
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.7));

    // On a computer with the older library, or none.
    for libraries in [old, Libraries::none()] {
        rig = rig.reopened(libraries);
        assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.7));
        rig.set_wet(cue, 0.3);
        assert_eq!((rig.follow(), rig.chain(cue).is_changed(0)), (vec![], true), "not adopted by the older");
        rig.undo();
        assert!(!rig.session.editor.is_dirty() && !rig.chain(cue).is_changed(0));
    }
    // The preset gone from the library, and one of its name stored anew.
    let libraries = rig.libraries();
    let mut rig = rig.reopened(libraries);
    let mut library = (*rig.session.libraries.library(rig.library).unwrap()).clone();
    library.chains.clear();
    rig.session.libraries.save(library).unwrap();
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![], 0.7));
    rig.store(&[reverb(0.6)]);
    assert_eq!((rig.follow(), rig.wet(cue)), (vec![updated(1, 0)], 0.6));
    rig.end();
}

#[test]
fn a_change_stored_in_the_preset_reaches_the_other_cues() {
    let mut rig = Rig::new("follow-store");
    let (changed, other) = (rig.follower(), rig.follower());
    rig.set_wet(changed, 0.5);
    let effects = rig.chain(changed).to_vec();
    rig.session.libraries.replace_chain(&rig.cave, &effects).unwrap();
    assert_eq!(rig.follow(), [updated(1, 0)]);
    assert_eq!((rig.wet(changed), rig.wet(other)), (0.5, 0.5));
    assert!(!rig.chain(changed).is_changed(0));
    assert_eq!(rig.chain(changed).presets()[0].revision, rig.chain(other).presets()[0].revision);
    // The step is that of the other cue; the preset stays as it was stored.
    rig.undo();
    assert_eq!((rig.follow(), rig.wet(changed), rig.wet(other)), (vec![], 0.5, 0.3));
    rig.undo();
    assert_eq!((rig.follow(), rig.wet(changed)), (vec![], 0.3));

    // Without another cue it is no step at all.
    rig.set_wet(changed, 0.9);
    edit(&mut rig.session, EditOp::Delete { ids: vec![other] }).unwrap();
    let effects = rig.chain(changed).to_vec();
    rig.session.libraries.replace_chain(&rig.cave, &effects).unwrap();
    assert_eq!((rig.follow(), rig.chain(changed).is_changed(0)), (vec![], false));
    rig.undo();
    assert!(rig.session.show().cue(other).is_some(), "the cue deleted before it");
    let bundled = ChainRef { library: Uuid::new_v4(), ..rig.cave.clone() };
    assert!(rig.session.libraries.replace_chain(&bundled, &effects).is_err());
    rig.end();
}

/// A value dragged past what the preset has now is still one step.
#[test]
fn a_dragged_value_that_meets_the_preset_is_one_step() {
    let mut rig = Rig::new("follow-drag");
    let cue = rig.follower();
    rig.set_wet(cue, 0.5);
    rig.store(&[reverb(0.7)]);
    for wet in [0.6, 0.7, 0.8] {
        let mut cue = rig.session.show().cue(cue).unwrap().clone();
        cue.kind.effects_mut().unwrap()[0].kind.set_value(EffectValue::Wet, wet);
        let op = EditOp::UpdateCue { cue: Box::new(cue) };
        rig.session.edit_in_run(op, 1, &mut Vec::new()).unwrap();
        assert_eq!(rig.follow(), []);
    }
    rig.undo();
    assert_eq!(rig.wet(cue), 0.5);
    rig.end();
}

#[test]
fn copies_follow_wherever_they_go() {
    let mut rig = Rig::new("follow-copies");
    let cue = rig.follower();
    edit(&mut rig.session, EditOp::Copy { ids: vec![cue] }).unwrap();
    rig.store(&[reverb(0.7)]);
    assert_eq!(rig.follow(), [updated(1, 0)]);
    // One copied before, a linked one, and one in a group.
    edit(&mut rig.session, EditOp::Paste { after: None, linked: false }).unwrap();
    assert_eq!(rig.follow(), [updated(1, 0)]);
    let pasted = rig.session.show().cues.last().unwrap().id;
    assert_eq!(rig.wet(pasted), 0.7);
    edit(&mut rig.session, EditOp::Duplicate { id: cue, linked: true }).unwrap();
    edit(&mut rig.session, EditOp::Group { ids: vec![pasted] }).unwrap();
    rig.store(&[reverb(0.8), limiter()]);
    assert_eq!(rig.follow(), [updated(3, 0)]);
    let chains = rig.session.show().preset_chains();
    assert!(chains.iter().all(|(_, chain)| chain.len() == 2 && !chain.is_changed(0)));
    assert!(chains.iter().all(|(owner, _)| matches!(owner, ChainOwner::Cue(_))));
    let linked: Vec<_> = rig.session.show().cues.iter().filter(|cue| cue.link.is_some()).collect();
    assert_eq!((linked.len(), linked[0].kind.chain()), (2, linked[1].kind.chain()));
    rig.end();
}

#[test]
fn a_version_without_room_in_the_chain_waits() {
    let mut rig = Rig::new("follow-room");
    let mut own = Chain::from(vec![limiter(); jq_show::MAX_EFFECTS - 1]).copy();
    own.append(Chain::from(rig.cave.clone()).copy());
    let cue = rig.cue(own);
    rig.store(&[reverb(0.7), limiter()]);
    assert_eq!((rig.follow(), rig.chain(cue).len()), (vec![], jq_show::MAX_EFFECTS));
    let mut fewer = rig.session.show().cue(cue).unwrap().clone();
    fewer.kind.effects_mut().unwrap().remove(0);
    edit(&mut rig.session, EditOp::UpdateCue { cue: Box::new(fewer) }).unwrap();
    assert_eq!((rig.follow(), rig.chain(cue).len()), (vec![updated(1, 0)], jq_show::MAX_EFFECTS));
    rig.end();
}

/// Two presets of a chain that has room for one of them: the other waits, and is followed once there is room.
#[test]
fn of_two_presets_the_one_without_room_waits() {
    let mut rig = Rig::new("follow-room-for-one");
    let mut own = Chain::from(vec![limiter(); jq_show::MAX_EFFECTS - 3]).copy();
    own.append(Chain::from(rig.cave.clone()).copy());
    own.append(Chain::from(rig.cave.clone()).copy());
    let cue = rig.cue(own);
    rig.store(&[reverb(0.7), limiter()]);
    let revisions = |rig: &Rig| -> Vec<_> {
        rig.chain(cue).presets().iter().map(|from| (from.revision, from.declined)).collect()
    };
    assert_eq!((rig.follow(), rig.chain(cue).len()), (vec![updated(1, 0)], jq_show::MAX_EFFECTS));
    assert_eq!(revisions(&rig), [(3, None), (2, None)]);
    let mut fewer = rig.session.show().cue(cue).unwrap().clone();
    fewer.kind.effects_mut().unwrap().remove(0);
    edit(&mut rig.session, EditOp::UpdateCue { cue: Box::new(fewer) }).unwrap();
    assert_eq!((rig.follow(), rig.chain(cue).len()), (vec![updated(1, 0)], jq_show::MAX_EFFECTS));
    assert_eq!(revisions(&rig), [(3, None), (3, None)]);
    rig.end();
}
