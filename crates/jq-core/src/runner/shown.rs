//! The show the runner plays, with what finds its cues.

use std::collections::HashMap;
use std::ops::Deref;

use jq_show::{Cue, CueId, CueStart, MarkTrigger, Show, Targets, with_inner};

/// The show, whose cues are found by their id without going through all of them. With each start, all that may come is
/// looked up several times over, which are thousands of own cues of triggers in a large show.
pub(super) struct Shown {
    show: Show,
    /// Behind which of [`Show::hosts`] each cue is: itself, inside it or an own cue of a trigger there.
    hosts: HashMap<CueId, usize>,
}

impl Shown {
    pub(super) fn new(show: Show) -> Self {
        Self { hosts: hosts_of(&show), show }
    }

    /// Changes the show by `change`, in place.
    pub(super) fn change<T>(&mut self, change: impl FnOnce(&mut Show) -> T) -> T {
        let changed = change(&mut self.show);
        self.hosts = hosts_of(&self.show);
        changed
    }

    /// [`Show::cue`].
    pub(super) fn cue(&self, id: CueId) -> Option<&Cue> {
        self.show.hosts().nth(*self.hosts.get(&id)?)?.find(id)
    }

    /// [`Show::chosen_targets`].
    pub(super) fn chosen_targets(&self, id: CueId, targets: &Targets) -> Vec<CueId> {
        if !matches!(targets, Targets::Trigger(_)) {
            return self.show.chosen_targets(id, targets);
        }
        let host = self.hosts.get(&id).and_then(|&at| self.show.hosts().nth(at));
        let has = |of: &&Cue| of.triggers().any(|(_, own)| own.own_cue().is_some_and(|cue| cue.holds(id)));
        host.and_then(|host| with_inner([host]).into_iter().find(has)).map(|of| of.id).into_iter().collect()
    }

    /// [`Show::started_by`].
    pub(super) fn started_by<'a>(&'a self, trigger: &'a MarkTrigger) -> Option<&'a Cue> {
        match trigger.starts.as_ref()? {
            CueStart::Own(cue) => Some(cue),
            CueStart::Link(id) => {
                let host = self.show.cues.get(*self.hosts.get(id)?)?;
                host.find(*id).filter(|cue| host.holds(cue.id) && !cue.is_scene())
            }
        }
    }
}

impl Deref for Shown {
    type Target = Show;

    fn deref(&self) -> &Show {
        &self.show
    }
}

fn hosts_of(show: &Show) -> HashMap<CueId, usize> {
    let mut hosts = HashMap::new();
    for (at, host) in show.hosts().enumerate() {
        for cue in host.with_own() {
            hosts.entry(cue.id).or_insert(at);
        }
    }
    hosts
}

#[cfg(test)]
mod tests {
    use jq_show::*;

    use super::Shown;

    fn sound(marks: Vec<Mark>) -> Cue {
        let mut sound = SoundCue::new("a.wav");
        sound.marks = marks;
        Cue::new(CueKind::Sound(sound))
    }

    fn group(cues: Vec<Cue>) -> Cue {
        Cue::new(CueKind::Group(GroupCue { cues, ..GroupCue::default() }))
    }

    /// Wherever a cue is, it is the one the show itself finds, and so is what a trigger starts.
    #[test]
    fn it_finds_what_the_show_finds() {
        let own = |cue: Cue| CueStart::Own(Box::new(cue));
        let (inner, button) =
            (sound(Vec::new()), sound(vec![Mark::trigger(1.0, Some(own(sound(Vec::new()))))]));
        let scene = Cue::new(CueKind::Scene(SceneCue::default()));
        let in_own = group(vec![sound(Vec::new())]);
        let links = [inner.id, button.id, scene.id, in_own.id, CueId::new()];
        let mut marks: Vec<Mark> = links.map(|id| Mark::trigger(2.0, Some(CueStart::Link(id)))).into();
        marks.extend([Mark::trigger(3.0, Some(own(in_own))), Mark::trigger(4.0, None)]);
        let mut show = Show { cues: vec![group(vec![inner, sound(marks)]), scene], ..Show::default() };
        let mut page = BoardPage::new("1".into());
        let content = ButtonContent::Cue(Box::new(button));
        page.buttons.push(BoardButton { id: ButtonId::new(), cell: Cell { column: 0, row: 0 }, content });
        show.soundboard.push(page);

        let mut shown = Shown::new(show);
        shown.change(|show| show.cues.push(sound(vec![Mark::trigger(1.0, Some(own(sound(Vec::new()))))])));
        let all: Vec<CueId> = shown.all().into_iter().map(|cue| cue.id).chain([CueId::new()]).collect();
        assert_eq!(all.len(), 11);
        for id in all {
            assert_eq!(shown.cue(id), Show::cue(&shown, id));
            let of = Targets::Trigger(TriggerKeyword::Trigger);
            assert_eq!(shown.chosen_targets(id, &of), Show::chosen_targets(&shown, id, &of));
        }
        for trigger in shown.all().into_iter().flat_map(Cue::triggers).map(|(_, trigger)| trigger) {
            assert_eq!(shown.started_by(trigger), Show::started_by(&shown, trigger));
        }
    }
}
