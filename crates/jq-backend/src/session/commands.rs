//! Lines of the command panel, carried out with the same edits and actions as the UI's.

use std::collections::HashSet;

use jq_core::Notice;
use jq_core::command::{self, Command, Done, Field, Scene};
use jq_core::error::Error;
use jq_show::{Chain, CueId, CueKind, EffectId, Show, with_inner};

use super::Session;
use super::edit::EditOp;
use super::loudness::{normalization, set_offsets};

impl Session {
    /// Does what was typed into the command line, `selected` being the selected cues: what came of it, or why it does
    /// nothing. The first of the pair: whether the show changed.
    pub fn command(
        &mut self,
        command: &Command,
        selected: &[CueId],
        notices: &mut Vec<Notice>,
    ) -> (bool, Result<Result<Done, command::Problem>, Error>) {
        let mut plan = match self.command_plan(command, selected) {
            Ok(plan) => plan,
            Err(problem) => return (false, Ok(Err(problem))),
        };
        let (rejected, revision) = (self.runner.go_rejected(), self.editor.revision());
        let (show_mode, clipboard) = (self.settings.show_mode, self.clipboard.is_empty());
        let before = adds_cues(plan.edit.as_ref()).then(|| self.listed_cues());
        let done = match &mut plan.edit {
            Some(command::Edit::Undo(count)) => self.history_steps(count, true, notices),
            Some(command::Edit::Redo(count)) => self.history_steps(count, false, notices),
            Some(edit) => self.command_edit(edit, &plan.cues, notices),
            None => self.run_incoming(plan.incoming.clone(), notices).map(|_| ()),
        };
        let locked_out = self.runner.go_rejected() != rejected;
        let changed = self.editor.revision() != revision
            || self.settings.show_mode != show_mode
            || self.clipboard.is_empty() != clipboard;
        let added = before.map(|before| self.added_since(&before)).unwrap_or_default();
        (changed, done.map(|()| Ok(Done { plan, locked_out, added, revision: 0 })))
    }

    /// Lets `ask` look at what a command is about, `selected` being the selected cues.
    pub(super) fn with_scene<T>(&self, selected: &[CueId], ask: impl FnOnce(&Scene<'_>) -> T) -> T {
        let runner = &self.runner;
        let (curves, chains) = (self.libraries.curves(), self.libraries.chains());
        let scene = Scene {
            show: runner.show(),
            playhead: runner.playhead_cue(),
            selected,
            active: &|| runner.running_roots(),
            runs: &|cue| runner.runs(cue),
            lengths: &|cue, index| self.file_length(runner.show(), cue, index),
            edit: !self.settings.show_mode,
            undo: self.editor.can_undo(),
            redo: self.editor.can_redo(),
            clipboard: !self.clipboard.is_empty(),
            curves: &curves,
            chains: &chains,
        };
        ask(&scene)
    }

    /// Every cue of the list, those in groups too.
    fn listed_cues(&self) -> HashSet<CueId> {
        with_inner(&self.editor.show().cues).into_iter().map(|cue| cue.id).collect()
    }

    /// The cues of the list that are not in `before`, without those inside a new group.
    fn added_since(&self, before: &HashSet<CueId>) -> Vec<CueId> {
        let show = self.editor.show();
        let is_new = |id: CueId| !before.contains(&id);
        let in_new = |id: CueId| show.parent(id).is_some_and(|group| is_new(group.id));
        let cues = with_inner(&show.cues).into_iter().map(|cue| cue.id);
        cues.filter(|id| is_new(*id) && !in_new(*id)).collect()
    }

    /// Takes back (`undo`) or redoes `count` edits, or as many as there are; `count` is how many it were then.
    fn history_steps(&mut self, count: &mut u32, undo: bool, notices: &mut Vec<Notice>) -> Result<(), Error> {
        let mut done = 0;
        while done < *count && if undo { self.editor.can_undo() } else { self.editor.can_redo() } {
            match self.edit(if undo { EditOp::Undo } else { EditOp::Redo }, notices) {
                Ok(_) => done += 1,
                Err(e) if done == 0 => return Err(e),
                // Those before it are done, and `count` tells how many.
                Err(_) => break,
            }
        }
        *count = done;
        Ok(())
    }

    /// Does `edit` to `cues` as one undo step; none if it leaves them as they are.
    fn command_edit(
        &mut self,
        edit: &command::Edit,
        cues: &[CueId],
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        use command::{Edit, ModeStep, Spot};
        let ids = cues.to_vec();
        let op = match edit {
            Edit::Set(settings) => self.set_op(settings, cues, notices),
            Edit::Bus { bus, level_db, effects } => {
                return self.bus_edit(bus, *level_db, effects.as_ref(), notices);
            }
            Edit::Items(playlist) => {
                let same = self.editor.show().cue(playlist.id) == Some(&**playlist);
                EditOp::UpdateCues { cues: if same { Vec::new() } else { vec![(**playlist).clone()] } }
            }
            Edit::Delete => EditOp::Delete { ids },
            Edit::Duplicate { linked, at: Some(Spot { group, index, .. }) } => {
                EditOp::DuplicateInto { ids, group: *group, index: *index, linked: *linked }
            }
            Edit::Duplicate { linked, at: None } => match ids[..] {
                [id] => EditOp::Duplicate { id, linked: *linked },
                _ => return Ok(()),
            },
            Edit::Link { source } => {
                EditOp::LinkCues { source: *source, ids: std::iter::once(*source).chain(ids).collect() }
            }
            Edit::Unlink => EditOp::UnlinkCues { ids },
            Edit::Group => EditOp::Group { ids },
            Edit::Ungroup => EditOp::Ungroup { ids },
            Edit::Copy => EditOp::Copy { ids },
            Edit::Cut => EditOp::Cut { ids },
            Edit::Paste { at, linked } => EditOp::PasteInto {
                group: at.and_then(|at| at.group),
                index: at.map(|at| at.index),
                linked: *linked,
            },
            Edit::Replace { swap } => EditOp::PasteReplace { ids, swap: *swap },
            Edit::PresetReset => EditOp::ResetToPreset { ids, fields: None },
            Edit::PresetDetach => EditOp::DetachPreset { ids },
            Edit::Move { group, to, .. } => EditOp::MoveInto { ids, group: *group, to: *to },
            Edit::Renumber => EditOp::Renumber,
            Edit::Modes(steps) => {
                return steps.iter().try_for_each(|step| match *step {
                    ModeStep::Show(show) => self.set_show_mode(show, notices),
                    ModeStep::Locked(locked) => self.edit(EditOp::LockShowMode { locked }, notices),
                });
            }
            // Done in steps by [`Self::history_steps`], or by the UI.
            Edit::Undo(_) | Edit::Redo(_) | Edit::Ui(_) | Edit::Help(_) => return Ok(()),
        };
        match &op {
            EditOp::UpdateCues { cues } if cues.is_empty() => Ok(()),
            EditOp::SetFlags { flags } if flags.is_empty() => Ok(()),
            _ => self.edit(op, notices),
        }
    }

    /// Sets the saved level and the effects of the bus `id`, as far as they are given and differ: what is there already
    /// changes nothing, not even how it plays now.
    fn bus_edit(
        &mut self,
        id: &str,
        level_db: Option<f64>,
        effects: Option<&Chain>,
        notices: &mut Vec<Notice>,
    ) -> Result<(), Error> {
        let show = self.editor.show();
        let Some(own) = show.bus(id) else { return Ok(()) };
        let level_db = level_db.filter(|level_db| own.level_db != *level_db);
        let effects = effects.filter(|effects| own.effects != **effects).cloned();
        // Those whose switch is another one: that takes the place of a live one.
        let was_off = |id| own.effects.iter().find(|own| own.id == id).map(|own| own.off);
        let new = effects.iter().flat_map(|chain| chain.iter());
        let switched = new.filter(|new| was_off(new.id).is_some_and(|off| off != new.off));
        let switched: Vec<EffectId> = switched.map(|effect| effect.id).collect();
        let bus = id.to_owned();
        let op = match (level_db, effects) {
            (None, None) => return Ok(()),
            (Some(level_db), None) => EditOp::SetBusLevel { bus, level_db },
            (None, Some(effects)) => EditOp::SetBusEffects { bus, effects },
            // As one edit.
            (Some(level_db), Some(effects)) => {
                let mut busses = show.busses.clone();
                if let Some(own) = busses.iter_mut().find(|own| own.id == id) {
                    (own.level_db, own.effects) = (level_db, effects);
                }
                EditOp::SetBusses { busses }
            }
        };
        self.edit(op, notices)?;
        if level_db.is_some() {
            self.runner.follow_saved_level(id);
        }
        switched.into_iter().for_each(|effect| self.runner.follow_saved_effect(id, effect));
        Ok(())
    }

    /// The length of file `index` of cue `id` (a sound cue's, a playlist's items), where it is known.
    fn file_length(&self, show: &Show, id: CueId, index: usize) -> Option<f64> {
        let file = match &show.cue(id)?.kind {
            CueKind::Sound(sound) if index == 0 => &sound.file,
            CueKind::Playlist(playlist) => &playlist.items.get(index)?.file,
            _ => return None,
        };
        self.media.get(file)?.duration
    }

    /// The edit that makes `settings` on `cues`, with only those it changes. Flags have one of their own, which show mode
    /// allows.
    fn set_op(&self, settings: &[command::Setting], cues: &[CueId], notices: &mut Vec<Notice>) -> EditOp {
        let show = self.editor.show();
        let on = command::Setting { field: Field::Normalized, to: command::Given::Word("on") };
        let mut changed =
            command::changed(settings, cues, show, &|cue, index| self.file_length(show, cue, index));
        if settings.contains(&on) {
            // The offsets come from what was measured of the files.
            let mut after = show.clone();
            for cue in changed {
                let id = cue.id;
                if let Some(now) = after.cue_mut(id) {
                    *now = cue;
                }
            }
            let (offsets, waiting) = normalization(&after, cues, false, |file| self.file_offset(file));
            if waiting > 0 {
                notices.push(Notice::NormalizeWaiting { count: waiting });
            }
            set_offsets(&mut after, &offsets, false);
            let differs = |id: &CueId| after.cue(*id).filter(|cue| show.cue(*id) != Some(cue)).cloned();
            changed = cues.iter().filter_map(differs).collect();
        }
        if settings.iter().all(|setting| setting.field.in_show_mode()) {
            return EditOp::SetFlags { flags: changed.into_iter().map(|cue| (cue.id, cue.flag)).collect() };
        }
        EditOp::UpdateCues { cues: changed }
    }
}

/// Whether `edit` puts cues into the list that were not there.
fn adds_cues(edit: Option<&command::Edit>) -> bool {
    use command::Edit;
    matches!(edit, Some(Edit::Duplicate { .. } | Edit::Paste { .. } | Edit::Replace { .. } | Edit::Group))
}
