//! The live inputs of the show in the engines, and what running cues hear of them.

use jq_show::{CueId, CueKind};

use super::Runner;
use super::active::Active;
use crate::inputs::{InputProblem, InputRoute, InputStatus};
use crate::notice::{CueName, Notice};
use crate::settings::InputPatches;

impl Runner {
    /// Brings the engines' input slots in line with what the show, the running cues, the preview and the settings want
    /// (see [`crate::inputs::Inputs`]).
    pub(super) fn sync_inputs(&mut self) {
        let playing = self.active.iter().filter_map(Active::input);
        let previewed = self.preview.as_ref().and_then(|p| p.input.as_deref());
        let (engine, preview) = (&mut self.engine, self.preview_engine.as_mut());
        self.inputs.sync(&self.settings.input_routing, playing, previewed, engine, preview);
        self.end_gone_meters();
    }

    /// What the engines need of the show's inputs now, in no certain order: whoever has the devices compares the ids
    /// ([`InputRoute::id`]) with those it serves already. To be looked at after each [`Runner::tick`].
    pub fn input_routes(&self) -> impl Iterator<Item = &InputRoute> {
        self.inputs.routes()
    }

    /// Hands in the reader for a route ([`InputRoute::id`]): it is heard from now on, in place of one handed in before.
    /// False if it was not taken (the route is gone, or the engine's queue is full) and is freed: a route that is still
    /// listed needs a new one then.
    pub fn connect_input(&mut self, route: u64, reader: jq_engine::InputReader) -> bool {
        self.inputs.connect(route, reader, &mut self.engine, self.preview_engine.as_mut())
    }

    /// How the input `input` (its id) is doing. To be told again whenever it may have changed, also after its route
    /// did, as a new source starts as [`InputStatus::Opening`]; true if it was news, so [`Runner::input_problem`] may
    /// give something else.
    pub fn set_input_status(&mut self, input: &str, status: InputStatus) -> bool {
        self.inputs.set_status(input, status)
    }

    /// Whether the input `input` (its id) is a program that at the moment also plays directly on the output of the show,
    /// and so is heard twice. To be told again as [`Runner::set_input_status`]. A running cue tells of it once: it goes
    /// with each pause of the program, which is also why it is no [`Runner::input_problem`].
    pub fn set_input_doubled(&mut self, input: &str, doubled: bool) {
        self.inputs.set_doubled(input, doubled);
    }

    /// Why a cue with the input `input` (its id) would not be heard, as far as show, settings and devices tell; `None`:
    /// all is well, or it is still being opened. Not that a program plays nothing at the moment or is muted, which is
    /// normal until its cue starts; of a running cue that is told by [`super::LiveState::dry`] and the notices.
    pub fn input_problem(&self, input: &str) -> Option<InputProblem> {
        let settings = &self.settings.input_routing;
        let problem = self.inputs.problem(&self.show, input, settings)?;
        let is_quiet = matches!(problem, InputProblem::Silent | InputProblem::Muted);
        let waits = is_quiet && self.inputs.is_program(input, settings);
        (!waits).then_some(problem)
    }

    /// Lets the inputs be these in place of the settings', to try them (settings dialog): all of them are taken in and
    /// metered, whether or not a cue uses them, and running cues are heard with them. `None` = the settings' again.
    /// Never part of the settings.
    pub fn hear_inputs(&mut self, inputs: Option<InputPatches>) {
        if self.inputs.tried != inputs {
            self.inputs.tried = inputs;
            self.sync_inputs();
        }
    }

    /// Tells that the live cue `cue`, just started, plays an input that is not heard. Of several with the same input at
    /// once one is named.
    pub(super) fn tell_dry(&mut self, id: CueId) {
        let Some(cue) = self.show.cue(id) else { return };
        let CueKind::Live(live) = &cue.kind else { return };
        let input = live.input.clone();
        let problem = self.why_dry(&input);
        let name = self.show.input_name(&input).to_owned();
        let cue = CueName::of(&self.show, cue);
        self.inputs.started(&input, problem.clone(), self.now);
        let Some(why) = problem else { return };
        let told = self.notices.iter_mut().find_map(|notice| match notice {
            Notice::LiveSilent { input, others, .. } if *input == name => Some(others),
            _ => None,
        });
        match told {
            Some(others) => *others += 1,
            None => self.notices.push(Notice::LiveSilent { cue, others: 0, input: name, why }),
        }
    }

    /// Why nothing is heard of `input`, if so: first what the show says, that it has no such input or too many.
    pub(super) fn why_dry(&self, input: &str) -> Option<InputProblem> {
        let settings = &self.settings.input_routing;
        self.inputs
            .problem(&self.show, input, settings)
            .or_else(|| self.inputs.heard_problem(input, settings))
    }

    /// The inputs once per tick: what the engines have given back, and what has changed for the running cues.
    pub(super) fn tend_inputs(&mut self) {
        self.sync_inputs();
        let playing = self.active.iter().filter(|a| !a.stopping).filter_map(Active::input);
        let playing: Vec<&str> = playing.collect();
        for (input, problem) in self.inputs.news(&playing, &self.settings.input_routing, self.now) {
            let input = self.show.input_name(&input).to_owned();
            self.notices.push(match problem {
                Some(why) => Notice::InputLost { input, why },
                None => Notice::InputBack { input },
            });
        }
        // (A paused one is heard only directly.)
        let heard = self.active.iter().filter(|a| !a.stopping && a.paused_at.is_none());
        let heard: Vec<&str> = heard.filter_map(Active::input).collect();
        for input in self.inputs.newly_doubled(&heard) {
            let input = self.show.input_name(&input).to_owned();
            self.notices.push(Notice::InputDoubled { input });
        }
    }
}
