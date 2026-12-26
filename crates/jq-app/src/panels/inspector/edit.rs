//! What the inspector edits: one cue (a draft of it) or several selected cues. The fields read and write through a
//! [`CueEdit`], so the same fields serve both; with several cues a field shows "mixed" ([`Shared::Mixed`]) where their
//! values differ.
//!
//! The model only decides; what it asks for ([`Outcome`]) the inspector's body sends: one cue's change as
//! `EditOp::UpdateCue` (a refusal puts the draft back, [`CueEdit::refused`]), several cues' as `EditOp::UpdateCues`,
//! a change while a slider is dragged as `Request::LiveCue` (running cues follow, no undo step). What a drag has changed so far is
//! kept across show events until the drag ends, so the thumb does not jump back and the drag's end does not commit
//! the old value.

use std::rc::Rc;

use jq_show::{Cue, CueId};

/// A change to a cue: what [`CueEdit::set`] writes into it.
pub type Patch = Rc<dyn Fn(&mut Cue)>;

/// Makes a [`Patch`].
pub fn patch(change: impl Fn(&mut Cue) + 'static) -> Patch {
    Rc::new(change)
}

/// A field's value over the edited cues: the one they share, or `Mixed` where they differ.
#[derive(Clone, Debug, PartialEq)]
pub enum Shared<T> {
    Same(T),
    Mixed,
}

impl<T> Shared<T> {
    /// Whether the cues' values differ.
    pub fn is_mixed(&self) -> bool {
        matches!(self, Shared::Mixed)
    }

    /// What an input shows: the value, or `None` when mixed.
    pub fn shown(self) -> Option<T> {
        match self {
            Shared::Same(value) => Some(value),
            Shared::Mixed => None,
        }
    }
}

/// The value `read` gives for every cue of `cues`, or `Mixed`. `None` without cues.
pub fn shared<T: PartialEq>(cues: &[Cue], read: impl Fn(&Cue) -> T) -> Option<Shared<T>> {
    let (first, rest) = cues.split_first()?;
    let value = read(first);
    Some(if rest.iter().all(|cue| read(cue) == value) { Shared::Same(value) } else { Shared::Mixed })
}

/// Tells a set of cues apart from another: their ids and types, in order. A new body is made
/// for another key, so its fields always edit the cues they were made for.
pub fn key_of<'a>(cues: impl IntoIterator<Item = &'a Cue>) -> String {
    cues.into_iter().map(|cue| format!("{:?}:{}", cue.id, cue.kind.type_name())).collect::<Vec<_>>().join(",")
}

/// What a [`CueEdit::set`] asks the inspector to send.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The draft as one edit (`EditOp::UpdateCue`); a refusal calls [`CueEdit::refused`].
    Update(Box<Cue>),
    /// The draft while a slider is dragged (`Request::LiveCue`): running cues follow, no undo step.
    Live(Box<Cue>),
    /// The changed cues as one edit (`EditOp::UpdateCues`); a refusal calls [`CueEdit::refused`].
    UpdateAll(Vec<Cue>),
}

/// The cues an inspector body edits.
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
    /// Several cues as last sent, until the show has them: the next change goes on top of them.
    sent: Option<Vec<Cue>>,
    /// Show mode: nothing can be changed.
    locked: bool,
}

impl CueEdit {
    /// For these cues (one, or several of the main list's selection).
    pub fn new(cues: Vec<Cue>, locked: bool) -> Self {
        let key = key_of(&cues);
        let ids = cues.iter().map(|cue| cue.id).collect();
        let draft = (cues.len() == 1).then(|| cues[0].clone());
        Self { key, ids, current: cues, draft, dragged: Vec::new(), sent: None, locked }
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

    /// More than one cue.
    #[cfg(test)]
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

    /// The one cue's draft; `None` with several cues.
    pub fn single(&self) -> Option<&Cue> {
        self.draft.as_ref()
    }

    /// Show mode: nothing can be changed.
    pub fn locked(&self) -> bool {
        self.locked
    }

    /// Show mode begins (`true`) or ends. It ends a drag, whose slider no longer tells: the draft is the show's cue
    /// again.
    pub fn lock(&mut self, locked: bool) {
        self.locked = locked;
        if locked && !self.dragged.is_empty() {
            self.dragged.clear();
            self.redraft();
        }
    }

    /// A slider is being dragged: what it has changed is heard, but not in the show yet.
    pub fn is_dragged(&self) -> bool {
        !self.dragged.is_empty()
    }

    /// The draft anew: the show's cue with a drag's changes over it.
    fn redraft(&mut self) {
        if let Some(draft) = &mut self.draft {
            draft.clone_from(&self.current[0]);
            for change in &self.dragged {
                change(draft);
            }
        }
    }

    /// The value all cues share, or `Mixed`.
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
        self.sent = None;
        self.redraft();
        true
    }

    /// Writes `patch` into every edited cue as one undo step. `live` (a slider being dragged, one cue only):
    /// running cues follow without an undo step; the drag ends with a `set` that is not live (an empty patch).
    pub fn set(&mut self, patch: Patch, live: bool) -> Outcome {
        let Some(draft) = &mut self.draft else {
            let mut cues = self.sent.take().unwrap_or_else(|| self.current.clone());
            cues.iter_mut().for_each(|cue| patch(cue));
            self.sent = Some(cues.clone());
            return Outcome::UpdateAll(cues);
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

    /// The backend refused a change: the fields show the show's cues again.
    pub fn refused(&mut self) {
        self.sent = None;
        self.redraft();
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
    fn show_mode_ends_a_drag() {
        let cue = wait("A");
        let mut edit = CueEdit::new(vec![cue.clone()], false);
        edit.set(patch(|cue| cue.pre_wait = 2.0), true);
        edit.lock(true);
        assert_eq!(edit.single().unwrap().pre_wait, 0.0, "never committed");
        edit.lock(false);
        let mut later = cue;
        later.pre_wait = 1.0;
        assert!(edit.refresh(&[&later]));
        assert_eq!(edit.single().unwrap().pre_wait, 1.0, "the drag's value is gone");
    }

    #[test]
    fn a_refusal_keeps_a_drag_under_way() {
        let mut edit = CueEdit::new(vec![wait("A")], false);
        edit.set(titled("Refused"), false);
        edit.set(patch(|cue| cue.pre_wait = 2.0), true);
        edit.refused();
        let draft = edit.single().unwrap();
        assert_eq!((draft.title.as_str(), draft.pre_wait), ("A", 2.0));
    }

    #[test]
    fn several_cues_keep_a_change_the_show_does_not_have_yet() {
        let (first, second) = (wait("A"), wait("B"));
        let mut edit = CueEdit::new(vec![first.clone(), second.clone()], false);
        edit.set(titled("Both"), false);
        let Outcome::UpdateAll(sent) = edit.set(patch(|cue| cue.pre_wait = 2.0), false) else {
            panic!("update all")
        };
        assert!(sent.iter().all(|cue| cue.title == "Both" && cue.pre_wait == 2.0), "{sent:?}");
        // Refused, or changed in the show: the next change starts from the show again.
        edit.refused();
        let Outcome::UpdateAll(sent) = edit.set(patch(|cue| cue.pre_wait = 3.0), false) else {
            panic!("update all")
        };
        assert_eq!(sent[0].title, "A");
        let mut later = first;
        later.title = "Later".into();
        assert!(edit.refresh(&[&later, &second]));
        let Outcome::UpdateAll(sent) = edit.set(patch(|_| {}), false) else { panic!("update all") };
        assert_eq!((sent[0].title.as_str(), sent[0].pre_wait), ("Later", 0.0));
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
