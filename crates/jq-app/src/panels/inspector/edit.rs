//! What the inspector edits (`app/src/lib/cueEdit.ts` and the edit model of `InspectorBody.svelte`): one cue (a
//! draft of it) or several selected cues. The fields read and write through a [`CueEdit`], so the same fields serve
//! both; with several cues a field shows "mixed" ([`Shared::Mixed`]) where their values differ.
//!
//! The model only decides; what it asks for ([`Outcome`]) the inspector's body sends: one cue's change as
//! `update_cue` (a refusal puts the draft back, [`CueEdit::refused`]), several cues' as `update_cues`, a change
//! while a slider is dragged as `live_cue` (running cues follow, no undo step). What a drag has changed so far is
//! kept across show events until the drag ends, so the thumb does not jump back and the drag's end does not commit
//! the old value.

use std::rc::Rc;

use jq_show::{Cue, CueId};

/// A change to a cue: what `set` writes into it (`Patch`, or the function form `(cue) => Patch`).
pub type Patch = Rc<dyn Fn(&mut Cue)>;

/// Makes a [`Patch`].
pub fn patch(change: impl Fn(&mut Cue) + 'static) -> Patch {
    Rc::new(change)
}

/// A field's value over the edited cues: the one they share, or `Mixed` (`MIXED`) where they differ.
#[derive(Clone, Debug, PartialEq)]
pub enum Shared<T> {
    Same(T),
    Mixed,
}

impl<T> Shared<T> {
    /// `isMixed`.
    pub fn is_mixed(&self) -> bool {
        matches!(self, Shared::Mixed)
    }

    /// `shown`: the value, or `None` when mixed (what an input shows).
    pub fn shown(self) -> Option<T> {
        match self {
            Shared::Same(value) => Some(value),
            Shared::Mixed => None,
        }
    }
}

/// The value `read` gives for every cue of `cues`, or `Mixed` (`shared`). `None` without cues.
pub fn shared<T: PartialEq>(cues: &[Cue], read: impl Fn(&Cue) -> T) -> Option<Shared<T>> {
    let (first, rest) = cues.split_first()?;
    let value = read(first);
    Some(if rest.iter().all(|cue| read(cue) == value) { Shared::Same(value) } else { Shared::Mixed })
}

/// Tells a set of cues apart from another: their ids and types, in order (the inspector's `key`). A new body is made
/// for another key, so its fields always edit the cues they were made for.
pub fn key_of<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> String {
    cues.into_iter().map(|cue| format!("{:?}:{}", cue.id, cue.kind.type_name())).collect::<Vec<_>>().join(",")
}

/// What a [`CueEdit::set`] asks the inspector to send.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing (no draft).
    Nothing,
    /// The draft as one edit (`update_cue`); a refusal calls [`CueEdit::refused`].
    Update(Box<Cue>),
    /// The draft while a slider is dragged (`live_cue`): running cues follow, no undo step.
    Live(Box<Cue>),
    /// The changed cues as one edit (`update_cues`); a refusal resets the fields.
    UpdateAll(Vec<Cue>),
}

/// The cues an inspector body edits (`CueEdit` with the body's draft).
pub struct CueEdit {
    /// The key of the cues it was made for.
    key: String,
    ids: Vec<CueId>,
    /// The cues as the show has them; a later show with other cues or types (the body about to go) keeps the last.
    current: Vec<Cue>,
    /// The copy of the one cue the fields edit; `None` with several cues.
    draft: Option<Cue>,
    /// What a slider drag has changed so far, applied again over every new draft until the drag ends.
    dragged: Vec<Patch>,
    /// Show mode: nothing can be changed.
    pub locked: bool,
}

impl CueEdit {
    /// For these cues (one, or several of the main list's selection).
    pub fn new(cues: Vec<Cue>, locked: bool) -> Self {
        let key = key_of(&cues);
        let ids = cues.iter().map(|cue| cue.id).collect();
        let draft = (cues.len() == 1).then(|| cues[0].clone());
        Self { key, ids, current: cues, draft, dragged: Vec::new(), locked }
    }

    /// The key it was made for.
    #[cfg(test)]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// The ids of the edited cues.
    pub fn ids(&self) -> &[CueId] {
        &self.ids
    }

    /// More than one cue: per-cue fields (file, hotkey, …) are left out.
    #[allow(dead_code, reason = "the fields of later steps of the inspector")]
    pub fn multi(&self) -> bool {
        self.draft.is_none()
    }

    /// The edited cues: the draft of one cue, or the selected cues.
    pub fn cues(&self) -> &[Cue] {
        match &self.draft {
            Some(draft) => std::slice::from_ref(draft),
            None => &self.current,
        }
    }

    /// The one cue's draft (`single`).
    pub fn single(&self) -> Option<&Cue> {
        self.draft.as_ref()
    }

    /// The value all cues share, or `Mixed` (`value`).
    pub fn value<T: PartialEq>(&self, read: impl Fn(&Cue) -> T) -> Shared<T> {
        shared(self.cues(), read).unwrap_or(Shared::Mixed)
    }

    /// Takes the cues as the show has them now (`cues` found by [`CueEdit::ids`], in order). Other cues or types
    /// keep the last ones. The draft follows a cue that changed in the show, with a drag's changes over it; returns
    /// whether anything changed.
    pub fn refresh(&mut self, cues: &[&Cue]) -> bool {
        let same =
            cues.len() == self.current.len() && cues.iter().zip(&self.current).all(|(new, old)| *new == old);
        if same || key_of(cues.iter().copied()) != self.key {
            return false;
        }
        self.current = cues.iter().map(|&cue| cue.clone()).collect();
        if self.draft.is_some() {
            let mut draft = self.current[0].clone();
            for change in &self.dragged {
                change(&mut draft);
            }
            self.draft = Some(draft);
        }
        true
    }

    /// Writes `patch` into every edited cue as one undo step (`set`). `live` (a slider being dragged, one cue only):
    /// running cues follow without an undo step; the drag ends with a `set` that is not live (an empty patch).
    pub fn set(&mut self, patch: Patch, live: bool) -> Outcome {
        if self.draft.is_none() {
            let changed = self
                .current
                .iter()
                .map(|cue| {
                    let mut copy = cue.clone();
                    patch(&mut copy);
                    copy
                })
                .collect();
            return Outcome::UpdateAll(changed);
        }
        let Some(draft) = self.draft.as_mut() else {
            return Outcome::Nothing;
        };
        patch(draft);
        if live {
            self.dragged.push(patch);
            Outcome::Live(Box::new(draft.clone()))
        } else {
            self.dragged.clear();
            Outcome::Update(Box::new(draft.clone()))
        }
    }

    /// The backend refused the one cue's change: the fields show the show's cue again.
    pub fn refused(&mut self) {
        if self.draft.is_some() {
            self.draft = self.current.first().cloned();
        }
    }
}

#[cfg(test)]
mod tests {
    use jq_show::{CueKind, WaitCue};

    use super::*;

    fn wait(title: &str) -> Cue {
        let mut cue = Cue::new(CueKind::Wait(WaitCue { duration: 1.0 }));
        cue.title = title.to_owned();
        cue
    }

    fn titled(title: &'static str) -> Patch {
        patch(move |cue| cue.title = title.to_owned())
    }

    #[test]
    fn several_cues_share_a_value_or_are_mixed() {
        let (first, second) = (wait("A"), wait("A"));
        let mut third = wait("C");
        third.color = Some("#ff0000".into());
        assert_eq!(
            shared(&[first.clone(), second.clone()], |cue| cue.title.clone()),
            Some(Shared::Same("A".into()))
        );
        let mixed = shared(&[first.clone(), third.clone()], |cue| cue.title.clone()).unwrap();
        assert!(mixed.is_mixed());
        assert_eq!(mixed.shown(), None);
        assert_eq!(
            shared(&[first, second, third], |cue| cue.number.clone()),
            Some(Shared::Same(String::new()))
        );
        assert_eq!(shared(&[], |cue: &Cue| cue.number.clone()), None);
    }

    #[test]
    fn one_cue_is_edited_in_its_draft() {
        let cue = wait("A");
        let mut edit = CueEdit::new(vec![cue.clone()], false);
        assert!(!edit.multi());
        let Outcome::Update(sent) = edit.set(titled("B"), false) else { panic!("an update") };
        assert_eq!((sent.id, sent.title.as_str()), (cue.id, "B"));
        assert_eq!(edit.value(|cue| cue.title.clone()), Shared::Same("B".into()));
        // Refused: the draft is the show's cue again.
        edit.refused();
        assert_eq!(edit.single().map(|cue| cue.title.as_str()), Some("A"));
    }

    #[test]
    fn the_draft_follows_the_show_and_keeps_a_drag() {
        let cue = wait("A");
        let mut edit = CueEdit::new(vec![cue.clone()], false);
        let Outcome::Live(_) = edit.set(patch(|cue| cue.pre_wait = 2.0), true) else { panic!("live") };
        // Another change arrives while the slider is held: the drag's value stays over it.
        let mut changed = cue.clone();
        changed.title = "Elsewhere".into();
        assert!(edit.refresh(&[&changed]));
        let draft = edit.single().unwrap();
        assert_eq!((draft.title.as_str(), draft.pre_wait), ("Elsewhere", 2.0));
        // The drag ends: committed, and later shows replace the draft as they are.
        let Outcome::Update(sent) = edit.set(patch(|_| {}), false) else { panic!("an update") };
        assert_eq!(sent.pre_wait, 2.0);
        let mut later = changed;
        later.title = "Later".into();
        assert!(edit.refresh(&[&later]));
        assert_eq!(edit.single().unwrap().pre_wait, 0.0);
    }

    #[test]
    fn other_cues_or_types_keep_the_last_ones() {
        let cue = wait("A");
        let mut edit = CueEdit::new(vec![cue.clone()], false);
        assert!(!edit.refresh(&[&wait("Other")]), "another cue");
        let mut retyped = cue.clone();
        retyped.kind = CueKind::Scene(Default::default());
        assert!(!edit.refresh(&[&retyped]), "another type");
        assert!(!edit.refresh(&[&cue]), "unchanged");
        assert_eq!(edit.single().map(|draft| draft.id), Some(cue.id));
    }

    #[test]
    fn several_cues_are_changed_together() {
        let (first, second) = (wait("A"), wait("B"));
        let mut edit = CueEdit::new(vec![first.clone(), second.clone()], false);
        assert!(edit.multi());
        assert!(edit.value(|cue| cue.title.clone()).is_mixed());
        let Outcome::UpdateAll(sent) = edit.set(titled("Both"), false) else { panic!("update all") };
        assert_eq!(
            sent.iter().map(|cue| (cue.id, cue.title.as_str())).collect::<Vec<_>>(),
            [(first.id, "Both"), (second.id, "Both")]
        );
        // Not changed locally: the fields show the show until its new view comes.
        assert!(edit.value(|cue| cue.title.clone()).is_mixed());
        assert_eq!(edit.key(), key_of(&[first, second]));
    }
}
