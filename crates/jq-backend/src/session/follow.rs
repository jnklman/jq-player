//! Effects taken from a library preset follow it: once the library has a later revision, they are brought to it.
//!
//! Only in edit mode, after whatever may have brought one or the other (a show opened, show mode left, a library
//! stored, installed or read again, an edit), as one undo step for all, told in a notice. What was changed by hand stays
//! ([`Chain::is_changed`]), and so does what is newer than the library here. A step that was undone is not made again:
//! the versions before it have a note that this revision is not wanted ([`ChainRef::declined`]).

use jq_core::Notice;
use jq_show::{Chain, ChainOwner, ChainRef, Show};

use super::Session;

/// What the presets were last compared with.
#[derive(Default)]
pub(super) struct Following {
    /// The libraries ([`crate::library::Libraries::reading`]) and the editor's revision then.
    seen: Option<(u64, u64)>,
    /// Revisions that reverting to the saved show took back.
    declined: Vec<ChainRef>,
}

/// A place in a chain that gets another version of its preset.
struct Step {
    owner: ChainOwner,
    at: usize,
    new: ChainRef,
    /// The effects are as in it already and only have to be noted as from there.
    adopts: bool,
    /// The whole chain once this step and those before it are made. A preset in it that has no room for its new version
    /// is as it was, to be followed when there is some.
    after: Chain,
}

impl Session {
    /// Brings effects that follow a preset to the revision it has now, if anything can have changed since the last
    /// call; whether the show changed.
    pub fn follow_presets(&mut self, notices: &mut Vec<Notice>) -> bool {
        let now = (self.libraries.reading(), self.editor.revision());
        if self.settings.show_mode || self.recovery.is_some() || self.following.seen == Some(now) {
            return false;
        }
        let steps = self.preset_steps();
        if !steps.is_empty() {
            // The history first, so that no undo leads to what would be followed again.
            let run = self.last_run.as_mut().filter(|run| run.revision == now.1);
            self.editor.amend(|show| steps.iter().for_each(|step| step.settle(show)));
            if let Some(run) = run {
                run.revision = self.editor.revision();
            }
            if steps.iter().any(|step| !step.adopts) {
                notices.push(told(&steps));
                self.editor.change(|show| steps.iter().for_each(|step| step.take(show)));
            }
            self.show_changed();
        }
        self.following.seen = Some((now.0, self.editor.revision()));
        !steps.is_empty()
    }

    /// What there is to be done.
    fn preset_steps(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        for (owner, chain) in self.editor.show().preset_chains() {
            let mut after = chain.clone();
            for (at, from) in chain.presets().iter().enumerate() {
                let Some(new) = self.libraries.chain(from) else { continue };
                let adopts =
                    chain.is_changed(at) && new.revision >= from.revision && chain.is_as_in(at, &new);
                let later = new.revision > from.revision.max(from.declined.unwrap_or(0));
                let declined = self.following.declined.contains(from);
                let follows = later && !declined && !chain.is_changed(at) && !new.is_like(from);
                if adopts {
                    after.adopt(at, &new);
                } else if !follows || !after.take(at, &new) {
                    continue;
                }
                steps.push(Step { owner: owner.clone(), at, new, adopts, after: after.clone() });
            }
        }
        steps
    }

    /// After the show was brought back to the saved one: what would be followed now stays as it was saved, until the show
    /// is opened again.
    pub(super) fn decline_presets(&mut self) {
        let from = |step: Step| {
            let show = self.editor.show();
            let chain = show.preset_chains().into_iter().find(|(owner, _)| *owner == step.owner)?.1;
            chain.presets().get(step.at).cloned()
        };
        let declined: Vec<ChainRef> = self.preset_steps().into_iter().filter_map(from).collect();
        self.following.declined.extend(declined);
    }
}

impl Step {
    fn chain<'a>(&self, show: &'a mut Show) -> Option<&'a mut Chain> {
        show.chain_mut(&self.owner)
    }

    /// Makes a version of the show, now or in the history, one that is not followed to this revision again; effects that
    /// are as in it are noted as from there.
    fn settle(&self, show: &mut Show) {
        let Some(chain) = self.chain(show) else { return };
        // (In another version the preset may be at another place, or twice.)
        for at in 0..chain.presets().len() {
            let from = &chain.presets()[at];
            if !from.is_of(&self.new) || from.revision > self.new.revision {
                continue;
            }
            // (A preset may differ from before only in what goes by a bus, which is no change here but is followed.)
            let as_new = chain.is_as_in(at, &self.new) && (chain.is_changed(at) || self.new.is_like(from));
            if as_new {
                chain.adopt(at, &self.new);
            } else if !chain.is_changed(at) && from.revision < self.new.revision {
                chain.decline(at, self.new.revision);
            }
        }
    }

    fn take(&self, show: &mut Show) {
        if let Some(chain) = self.chain(show) {
            *chain = self.after.clone();
        }
    }
}

/// What was brought up to date.
fn told(steps: &[Step]) -> Notice {
    let mut presets: Vec<String> = Vec::new();
    let mut owners: Vec<&ChainOwner> = Vec::new();
    for step in steps.iter().filter(|step| !step.adopts) {
        if !presets.contains(&step.new.name) {
            presets.push(step.new.name.clone());
        }
        if !owners.contains(&&step.owner) {
            owners.push(&step.owner);
        }
    }
    let cues = owners.iter().filter(|owner| matches!(owner, ChainOwner::Cue(_))).count();
    Notice::EffectsUpdated { presets, cues, busses: owners.len() - cues }
}
